//! Push to talk: record the default microphone as 24 kHz mono PCM16 (what
//! the brain transcribes), on a thread of its own, until told to stop.
//! WASAPI shared mode converts the device's own format for us.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVEFORMATEX, eCapture, eConsole,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};

/// The rate and format the brain takes.
pub const RATE: u32 = 24_000;
/// The longest one push to talk records (the brain's own cap is the same order).
const MAX: Duration = Duration::from_secs(60);

/// A recording in progress. `finish` stops it and returns the audio.
pub struct Recorder {
    stop: Arc<AtomicBool>,
    /// How loud the latest audio was (an f32, 0..1 RMS), for the orb.
    level: Arc<AtomicU32>,
    thread: JoinHandle<Result<Vec<u8>, String>>,
}

impl Recorder {
    /// Start recording the default microphone.
    pub fn start() -> Result<Recorder, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let level = Arc::new(AtomicU32::new(0));
        let meter = level.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let thread = std::thread::Builder::new()
            .name("vyom-mic".into())
            .spawn(move || record(&flag, &meter, &ready_tx))
            .map_err(|e| format!("microphone: {e}"))?;
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(Recorder { stop, level, thread }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                stop.store(true, Ordering::SeqCst);
                Err("microphone: did not start within 5 s".into())
            }
        }
    }

    /// How loud the microphone is right now: 0 silent, 1 full scale.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    /// Stop and return what was recorded.
    pub fn finish(self) -> Result<Vec<u8>, String> {
        self.stop.store(true, Ordering::SeqCst);
        self.thread
            .join()
            .map_err(|_| "microphone: the recorder crashed".to_string())?
    }
}

fn record(
    stop: &AtomicBool,
    level: &AtomicU32,
    ready: &std::sync::mpsc::Sender<Result<(), String>>,
) -> Result<Vec<u8>, String> {
    let fail = |what: &str, e: windows::core::Error| format!("microphone: {what}: {e}");
    // SAFETY: COM objects used on this thread only; buffers are copied
    // before ReleaseBuffer.
    let started = unsafe {
        (|| -> Result<(IAudioClient, IAudioCaptureClient), String> {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| fail("devices", e))?;
            let device = devices.GetDefaultAudioEndpoint(eCapture, eConsole).map_err(|_| {
                "microphone: none found. Plug one in, or check Settings > System > Sound > Input.".to_string()
            })?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(|e| fail("open", e))?;
            let format = WAVEFORMATEX {
                wFormatTag: 1, // WAVE_FORMAT_PCM
                nChannels: 1,
                nSamplesPerSec: RATE,
                nAvgBytesPerSec: RATE * 2,
                nBlockAlign: 2,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    2_000_000, // 200 ms buffer, in 100 ns units
                    0,
                    &format,
                    None,
                )
                .map_err(|_| {
                    "microphone: Windows refused it. Check Settings > Privacy & security > Microphone: \
                     'Let desktop apps access your microphone' must be on."
                        .to_string()
                })?;
            let capture: IAudioCaptureClient = client.GetService().map_err(|e| fail("capture", e))?;
            client.Start().map_err(|e| fail("start", e))?;
            Ok((client, capture))
        })()
    };
    let (client, capture) = match started {
        Ok(c) => {
            let _ = ready.send(Ok(()));
            c
        }
        Err(e) => {
            let _ = ready.send(Err(e.clone()));
            return Err(e);
        }
    };
    let mut pcm = Vec::new();
    let begun = Instant::now();
    while !stop.load(Ordering::SeqCst) && begun.elapsed() < MAX {
        std::thread::sleep(Duration::from_millis(10));
        let before = pcm.len();
        // SAFETY: as above.
        unsafe {
            loop {
                let size = capture.GetNextPacketSize().map_err(|e| fail("read", e))?;
                if size == 0 {
                    break;
                }
                let mut data = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .map_err(|e| fail("read", e))?;
                let bytes = frames as usize * 2;
                if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null() {
                    pcm.resize(pcm.len() + bytes, 0);
                } else {
                    pcm.extend_from_slice(std::slice::from_raw_parts(data, bytes));
                }
                capture.ReleaseBuffer(frames).map_err(|e| fail("read", e))?;
            }
        }
        if pcm.len() > before {
            level.store(crate::orb::rms(&pcm[before..]).to_bits(), Ordering::Relaxed);
        }
    }
    // SAFETY: stops our own stream.
    unsafe {
        let _ = client.Stop();
    }
    Ok(pcm)
}
