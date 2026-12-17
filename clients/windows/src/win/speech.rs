//! Free voice: Windows' own speech recognition (Windows.Media.SpeechRecognition),
//! the dictation Windows 10 and 11 ship with. No key, no account, nothing to
//! download. It needs Settings > Privacy & security > Speech > "Online speech
//! recognition" on; when it is off, `Heard::Ended` says so.
//!
//! One `Dictation` is one listening session, on a thread of its own. What it
//! hears comes back through `on`, from Windows' own threads.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Media::SpeechRecognition::{
    SpeechContinuousRecognitionCompletedEventArgs, SpeechContinuousRecognitionResultGeneratedEventArgs,
    SpeechContinuousRecognitionSession, SpeechRecognitionConfidence, SpeechRecognitionHypothesisGeneratedEventArgs,
    SpeechRecognitionResultStatus, SpeechRecognizer,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::Ref;

/// What Windows heard.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    /// Its current guess at the phrase being spoken; replaced by the next.
    Partial(String),
    /// A finished phrase.
    Final(String),
    /// The session is over: stopped, or Windows ended it. Sent once, last.
    Ended(Result<(), String>),
}

/// The longest one session may listen.
const LONGEST: Duration = Duration::from_secs(90);
/// Windows ends the session itself after this much silence. VYOM normally
/// stops it sooner (see app.rs); this is the backstop.
const SILENCE_100NS: i64 = 20 * 10_000_000;

enum Msg {
    Stop,
    Over(SpeechRecognitionResultStatus),
}

/// A listening session. `stop` (or dropping it) ends it; `Heard::Ended`
/// follows once Windows has given the last words.
pub struct Dictation {
    tx: Sender<Msg>,
}

impl Dictation {
    pub fn start(on: impl Fn(Heard) + Send + Sync + 'static) -> Result<Dictation, String> {
        let on: Arc<dyn Fn(Heard) + Send + Sync> = Arc::new(on);
        let (tx, rx) = channel();
        let over = tx.clone();
        std::thread::Builder::new()
            .name("vyom-speech".into())
            .spawn(move || {
                let result = listen(&on, over, &rx);
                on(Heard::Ended(result));
            })
            .map_err(|e| format!("speech: {e}"))?;
        Ok(Dictation { tx })
    }

    /// Stop listening; the last words and then `Ended` follow.
    pub fn stop(&self) {
        let _ = self.tx.send(Msg::Stop);
    }
}

impl Drop for Dictation {
    fn drop(&mut self) {
        self.stop();
    }
}

fn listen(on: &Arc<dyn Fn(Heard) + Send + Sync>, over: Sender<Msg>, rx: &Receiver<Msg>) -> Result<(), String> {
    // SAFETY: a COM apartment for this thread's WinRT calls.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let recognizer = SpeechRecognizer::new().map_err(|e| explain("start", &e))?;
    // No constraints: the free-form dictation Windows uses for typing by voice.
    let compiled = recognizer
        .CompileConstraintsAsync()
        .and_then(|op| op.join())
        .map_err(|e| explain("prepare", &e))?;
    let status = compiled.Status().map_err(|e| explain("prepare", &e))?;
    if status != SpeechRecognitionResultStatus::Success {
        return Err(status_text(status));
    }
    let session: SpeechContinuousRecognitionSession = recognizer
        .ContinuousRecognitionSession()
        .map_err(|e| explain("start", &e))?;
    let _ = session.SetAutoStopSilenceTimeout(TimeSpan {
        Duration: SILENCE_100NS,
    });

    let guess = on.clone();
    recognizer
        .HypothesisGenerated(&TypedEventHandler::new(
            move |_: Ref<SpeechRecognizer>, args: Ref<SpeechRecognitionHypothesisGeneratedEventArgs>| {
                if let Ok(text) = args.ok()?.Hypothesis()?.Text() {
                    let text = text.to_string_lossy();
                    if !text.trim().is_empty() {
                        guess(Heard::Partial(text));
                    }
                }
                Ok(())
            },
        ))
        .map_err(|e| explain("start", &e))?;
    let phrase = on.clone();
    session
        .ResultGenerated(&TypedEventHandler::new(
            move |_: Ref<SpeechContinuousRecognitionSession>,
                  args: Ref<SpeechContinuousRecognitionResultGeneratedEventArgs>| {
                let result = args.ok()?.Result()?;
                let sure = result.Confidence().unwrap_or(SpeechRecognitionConfidence::Rejected);
                let text = result.Text().map(|t| t.to_string_lossy()).unwrap_or_default();
                if sure != SpeechRecognitionConfidence::Rejected && !text.trim().is_empty() {
                    phrase(Heard::Final(text.trim().to_string()));
                }
                Ok(())
            },
        ))
        .map_err(|e| explain("start", &e))?;
    session
        .Completed(&TypedEventHandler::new(
            move |_: Ref<SpeechContinuousRecognitionSession>,
                  args: Ref<SpeechContinuousRecognitionCompletedEventArgs>| {
                let status = args.ok()?.Status()?;
                let _ = over.send(Msg::Over(status));
                Ok(())
            },
        ))
        .map_err(|e| explain("start", &e))?;

    session
        .StartAsync()
        .and_then(|op| op.join())
        .map_err(|e| explain("listen", &e))?;
    let outcome = match rx.recv_timeout(LONGEST) {
        Ok(Msg::Over(status)) => ended(status),
        Ok(Msg::Stop) | Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => {
            // Waits for the words still being recognised.
            let _ = session.StopAsync().and_then(|op| op.join());
            Ok(())
        }
    };
    let _ = recognizer.Close();
    outcome
}

/// How a session Windows ended went.
fn ended(status: SpeechRecognitionResultStatus) -> Result<(), String> {
    match status {
        SpeechRecognitionResultStatus::Success
        | SpeechRecognitionResultStatus::TimeoutExceeded
        | SpeechRecognitionResultStatus::PauseLimitExceeded
        | SpeechRecognitionResultStatus::UserCanceled => Ok(()),
        other => Err(status_text(other)),
    }
}

const TURN_ON: &str = "Windows speech is off. Turn on Settings > Privacy & security > Speech > \
                       Online speech recognition, then try again.";

fn status_text(status: SpeechRecognitionResultStatus) -> String {
    match status {
        SpeechRecognitionResultStatus::TopicLanguageNotSupported => {
            "Windows speech does not support your language. Add English in Settings > Time & language > \
             Speech."
                .into()
        }
        SpeechRecognitionResultStatus::NetworkFailure => {
            "Windows speech needs the internet. Check your connection, then try again.".into()
        }
        SpeechRecognitionResultStatus::MicrophoneUnavailable => {
            "No microphone for Windows speech. Check Settings > Privacy & security > Microphone.".into()
        }
        SpeechRecognitionResultStatus::AudioQualityFailure => {
            "Windows speech could not hear clearly. Move closer to the microphone.".into()
        }
        SpeechRecognitionResultStatus::GrammarCompilationFailure => TURN_ON.into(),
        other => format!("Windows speech stopped ({}).", other.0),
    }
}

fn explain(what: &str, e: &windows::core::Error) -> String {
    // 0x80045509: the user has not allowed online speech recognition.
    // 0x80070005: access denied, the same switch on some builds.
    match e.code().0 as u32 {
        0x8004_5509 | 0x8007_0005 => TURN_ON.into(),
        // 0x8004503A: no speech language installed.
        0x8004_503A => {
            "Windows speech has no language installed. Add one in Settings > Time & language > Speech.".into()
        }
        _ => format!("Windows speech could not {what}: {e}"),
    }
}
