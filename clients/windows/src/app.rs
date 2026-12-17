//! The Vyom app for Windows: a small task bar and the VYOM comet cursor.
//!
//! - The bar: a dark, rounded, always-on-top window at the bottom of the
//!   screen. Type a task, press Enter. It shows what Vyom is doing and what
//!   it said. Drag it anywhere; the x closes Vyom (and the brain it started).
//! - The cursor: the VYOM comet in a click-through, layered, topmost window.
//!   It follows the pointer as a companion; while a task runs its moon
//!   orbits, and it flies to every point Vyom plans to click.
//! - The brain: started at launch, in the background (no console window),
//!   unless one already listens; it stops when the app closes.
//!
//! Both windows are left out of screen capture, so the model sees the
//! screen as it is, not Vyom's own UI. Tasks run in dry-run mode, as the
//! Start menu entry did: Vyom plans and shows, and clicks or types nothing.
//! A log of every run goes to %TEMP%\vyom-app.log.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::Write;
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use vyom_client_core::protocol::DEFAULT_BRAIN_URL;
use vyom_client_core::runner::{self, FAKE_TARGET, RunHooks};
use vyom_client_core::{Observer, Progress};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, AlphaBlend, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BeginPaint, BitBlt,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    CreatePen, CreateSolidBrush, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, Ellipse, EndPaint, FF_DONTCARE, FW_BOLD, FW_NORMAL,
    FillRect, GetDC, HBRUSH, HDC, HFONT, HGDIOBJ, InvalidateRect, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, ReleaseDC,
    RoundRect, SRCCOPY, SelectObject, SetBkColor, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, SetFocus, VK_ESCAPE, VK_RETURN, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL,
    FindWindowW, GWL_EXSTYLE, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, HICON, HMENU, HTCAPTION, HTCLIENT, HWND_TOPMOST, ICON_BIG, ICON_SMALL,
    IDC_ARROW, IDYES, IsIconic, LR_DEFAULTCOLOR, LWA_ALPHA, LoadCursorW, MB_DEFBUTTON2, MB_ICONQUESTION,
    MB_ICONWARNING, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MSG, MessageBoxW, MoveWindow, PostMessageW,
    PostQuitMessage, RegisterClassW, SPI_GETWORKAREA, SW_HIDE, SW_RESTORE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageW, SetForegroundWindow,
    SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, SetWindowTextW,
    ShowWindow, SystemParametersInfoW, TranslateMessage, ULW_ALPHA, UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CTLCOLOREDIT, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_HOTKEY,
    WM_KEYDOWN, WM_LBUTTONUP, WM_NCHITTEST, WM_PAINT, WM_SETFONT, WM_SETICON, WM_TIMER, WNDCLASSW, WS_CHILD,
    WS_CLIPCHILDREN, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use crate::orb::Orb;
use crate::{CLIENT_NAME, brain, explain, win};

/// The comet's frames, 64 x 64 premultiplied BGRA, top-down: frame 0 is the
/// resting comet, 1..=12 its moon going round (assets/brand/vyom-cursor.svg).
static SPRITES: &[u8] = include_bytes!("../assets/cursor.bgra");
const SPRITE: i32 = 64;
/// The VYOM icon (PNG images in an .ico), for the taskbar and Alt+Tab.
static ICON: &[u8] = include_bytes!("../../../assets/brand/vyom.ico");
const ORBIT_FRAMES: usize = 12;
/// The listening orb's size, in 96-DPI pixels.
const ORB: i32 = 230;
/// Where the comet's tip is in a frame (3/30 of the box).
const TIP: f64 = SPRITE as f64 * 3.0 / 30.0;
/// The longest a task may run.
const TASK_SECONDS: &str = "300";

const BAR_W: i32 = 620;
const BAR_H: i32 = 132;
const EDIT_ID: i32 = 10;
const TIMER_ID: usize = 1;
const HOTKEY_TALK: i32 = 1;
/// A pause this long after words sends them.
const PAUSE_TO_SEND: Duration = Duration::from_millis(1600);
const WM_INBOX: u32 = WM_APP + 1;

const BG: u32 = rgb(0x0B, 0x10, 0x20);
const FIELD: u32 = rgb(0x15, 0x1C, 0x33);
const ACCENT: u32 = rgb(0x25, 0x63, 0xFF);
const TEXT: u32 = rgb(0xE8, 0xF4, 0xFF);
const DIM: u32 = rgb(0x8F, 0xA8, 0xC8);
const CYAN: u32 = rgb(0x22, 0xD3, 0xEE);
const RED: u32 = rgb(0xFF, 0x7A, 0x85);

const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

/// What the worker threads tell the window thread.
enum UiEvent {
    BrainReady(Result<Vec<String>, String>),
    Progress(Progress),
    Done(Result<String, String>),
    /// What Windows speech heard, for listening session `.0`.
    Heard(u64, win::speech::Heard),
}

static INBOX: Mutex<VecDeque<UiEvent>> = Mutex::new(VecDeque::new());
static BAR: AtomicIsize = AtomicIsize::new(0);
static BRAIN: Mutex<Option<brain::StartedBrain>> = Mutex::new(None);
/// The token the brain was started with, when this app started it: every
/// session proves it (vyom_client_core::owner), and only then may VYOM act.
static OWNER_TOKEN: Mutex<Option<String>> = Mutex::new(None);

/// 48 random letters and digits from the system's secure generator.
fn random_secret() -> Result<String, String> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut bytes = [0u8; 48];
    // SAFETY: fills our own buffer.
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
        .ok()
        .map_err(|e| format!("random: {e}"))?;
    // 62 letters: the small bias of `% 62` does not matter for a nonce or a
    // 285-bit token.
    Ok(bytes
        .iter()
        .map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char)
        .collect())
}

fn post(e: UiEvent) {
    INBOX.lock().unwrap_or_else(|e| e.into_inner()).push_back(e);
    let bar = BAR.load(Ordering::SeqCst);
    if bar != 0 {
        // SAFETY: posting to our own window; a closed one just drops it.
        unsafe {
            let _ = PostMessageW(Some(HWND(bar as *mut _)), WM_INBOX, WPARAM(0), LPARAM(0));
        }
    }
}

fn log(line: &str) {
    let path = std::env::temp_dir().join("vyom-app.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
}

#[derive(PartialEq)]
enum BrainState {
    Starting,
    Ready,
    Failed,
}

struct Flight {
    from: (f64, f64),
    to: (f64, f64),
    start: Instant,
}

struct State {
    bar: HWND,
    edit: HWND,
    overlay: HWND,
    scale: f64,
    status: String,
    detail: String,
    error: bool,
    brain: BrainState,
    running: bool,
    points: VecDeque<(f64, f64)>,
    flight: Option<Flight>,
    hold_until: Option<Instant>,
    pos: (f64, f64),
    frame: usize,
    last_frame: Instant,
    sprite_dc: HDC,
    fonts: [HFONT; 3],
    field_brush: HBRUSH,
    /// Act: VYOM moves the pointer and types (drive mode). Off at start.
    act: bool,
    /// The user agreed to Act in this run of the app.
    consented: bool,
    /// The last window in front that is not VYOM's: tasks start there.
    last_front: isize,
    /// Push to talk in progress.
    listening: Option<Listening>,
    /// Listening sessions so far: tells a late word from an old one apart.
    listens: u64,
    /// The orb shown while listening, and the window and pixels it is drawn in.
    orb: Orb,
    orb_win: HWND,
    orb_dc: HDC,
    orb_bits: usize,
    orb_px: i32,
    orb_drawn: Instant,
    orb_shown: bool,
}

/// One push to talk. Windows speech turns it into words for free; the
/// recording measures the voice for the orb, and is sent to the brain's
/// cloud speech service only when Windows speech is not available.
struct Listening {
    id: u64,
    dictation: Option<win::speech::Dictation>,
    rec: Option<win::mic::Recorder>,
    /// Finished phrases so far.
    heard: String,
    /// The phrase being spoken, as Windows guesses it.
    partial: String,
    began: Instant,
    /// When words last came.
    last: Option<Instant>,
    /// When it was told to stop, waiting for the last words.
    stopping: Option<Instant>,
}

impl Listening {
    /// Everything heard, the unfinished phrase included.
    fn words(&self) -> String {
        let mut text = self.heard.clone();
        if !self.partial.trim().is_empty() {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(self.partial.trim());
        }
        text
    }
}

/// What the user asked: typed, or spoken (24 kHz mono PCM16).
enum Request {
    Text(String),
    Audio(Vec<u8>),
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

/// Run the app until its bar closes.
pub fn run() -> Result<(), String> {
    // SAFETY: plain Win32 calls on this thread, which runs the message loop.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // One Vyom at a time: a second start brings the first one forward.
        if let Ok(other) = FindWindowW(w!("VyomBar"), PCWSTR::null()) {
            let _ = ShowWindow(other, SW_RESTORE);
            let _ = SetForegroundWindow(other);
            return Ok(());
        }
        let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let cursor = LoadCursorW(None, IDC_ARROW).map_err(|e| e.to_string())?;
        let big = icon(0).or_else(|| icon(48));
        let small = icon(32).or_else(|| icon(16));
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(bar_proc),
            hIcon: big.unwrap_or_default(),
            hInstance: instance.into(),
            lpszClassName: w!("VyomBar"),
            hCursor: cursor,
            ..Default::default()
        });
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(overlay_proc),
            hInstance: instance.into(),
            lpszClassName: w!("VyomCursor"),
            ..Default::default()
        });
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(overlay_proc),
            hInstance: instance.into(),
            lpszClassName: w!("VyomOrb"),
            ..Default::default()
        });

        let bar = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_APPWINDOW,
            w!("VyomBar"),
            w!("VYOM"),
            WS_POPUP | WS_CLIPCHILDREN | WS_MINIMIZEBOX | WS_SYSMENU,
            0,
            0,
            BAR_W,
            BAR_H,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .map_err(|e| e.to_string())?;
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            10,
            10,
            Some(bar),
            Some(HMENU(EDIT_ID as isize as *mut _)),
            Some(instance.into()),
            None,
        )
        .map_err(|e| e.to_string())?;
        let overlay = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("VyomCursor"),
            w!("VYOM cursor"),
            WS_POPUP,
            0,
            0,
            SPRITE,
            SPRITE,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .map_err(|e| e.to_string())?;
        // The listening orb: shown above the bar while the mic is on.
        let orb_win = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("VyomOrb"),
            w!("VYOM listening"),
            WS_POPUP,
            0,
            0,
            ORB,
            ORB,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .map_err(|e| e.to_string())?;
        let _ = SetWindowDisplayAffinity(orb_win, WDA_EXCLUDEFROMCAPTURE);
        for (kind, i) in [(ICON_BIG, big), (ICON_SMALL, small)] {
            if let Some(i) = i {
                SendMessageW(bar, WM_SETICON, Some(WPARAM(kind as usize)), Some(LPARAM(i.0 as isize)));
            }
        }
        // Rounded corners on Windows 11; ignored before.
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            bar,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const _ as *const _,
            std::mem::size_of_val(&round) as u32,
        );
        // Keep Vyom's own UI out of what is shared with the model.
        let _ = SetWindowDisplayAffinity(bar, WDA_EXCLUDEFROMCAPTURE);
        let _ = SetWindowDisplayAffinity(overlay, WDA_EXCLUDEFROMCAPTURE);

        let mut cur = POINT::default();
        let _ = GetCursorPos(&mut cur);
        STATE.with(|s| {
            *s.borrow_mut() = Some(State {
                bar,
                edit,
                overlay,
                scale: 1.0,
                status: "Starting the VYOM brain…".into(),
                detail: "This takes a few seconds the first time.".into(),
                error: false,
                brain: BrainState::Starting,
                running: false,
                points: VecDeque::new(),
                flight: None,
                hold_until: None,
                pos: (cur.x as f64, cur.y as f64),
                frame: 0,
                last_frame: Instant::now(),
                sprite_dc: sprite_dc(),
                fonts: [HFONT::default(); 3],
                field_brush: CreateSolidBrush(COLORREF(FIELD)),
                act: false,
                consented: false,
                last_front: 0,
                listening: None,
                listens: 0,
                orb: Orb::default(),
                orb_win,
                orb_dc: HDC::default(),
                orb_bits: 0,
                orb_px: 0,
                orb_drawn: Instant::now(),
                orb_shown: false,
            })
        });
        layout(bar, true);
        let _ = ShowWindow(bar, windows::Win32::UI::WindowsAndMessaging::SW_SHOW);
        let _ = ShowWindow(overlay, SW_SHOWNOACTIVATE);
        let _ = SetForegroundWindow(bar);
        let _ = SetFocus(Some(edit));
        BAR.store(bar.0 as isize, Ordering::SeqCst);
        let _ = SetTimer(Some(bar), TIMER_ID, 16, None);
        // Push to talk from any window.
        if RegisterHotKey(
            Some(bar),
            HOTKEY_TALK,
            MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT,
            VK_SPACE.0 as u32,
        )
        .is_err()
        {
            log("voice: Ctrl+Shift+Space is taken by another app; use the mic button");
        }

        std::thread::spawn(|| {
            let exe = std::env::current_exe().unwrap_or_default();
            let token = random_secret().ok();
            let result =
                brain::ensure_owned(DEFAULT_BRAIN_URL, &exe, brain::START_WAIT, token.as_deref()).map(|started| {
                    let mut notes = started.as_ref().map(|b| b.notes()).unwrap_or_default();
                    if started.is_some() {
                        *OWNER_TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = token;
                    } else {
                        notes.insert(
                            0,
                            "note: another VYOM brain is running, so Act is off. Close it, then reopen VYOM.".into(),
                        );
                    }
                    *BRAIN.lock().unwrap_or_else(|e| e.into_inner()) = started;
                    notes
                });
            post(UiEvent::BrainReady(result));
        });

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_KEYDOWN && msg.hwnd == edit {
                if msg.wParam.0 == VK_RETURN.0 as usize {
                    submit();
                    continue;
                }
                if msg.wParam.0 == VK_ESCAPE.0 as usize {
                    let _ = ShowWindow(bar, windows::Win32::UI::WindowsAndMessaging::SW_MINIMIZE);
                    continue;
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    BAR.store(0, Ordering::SeqCst);
    // Stops the brain this app started.
    drop(BRAIN.lock().unwrap_or_else(|e| e.into_inner()).take());
    Ok(())
}

/// The image of `size` pixels (0 means 256) from the .ico, as an icon.
unsafe fn icon(size: u8) -> Option<HICON> {
    let count = u16::from_le_bytes([*ICON.get(4)?, *ICON.get(5)?]) as usize;
    for i in 0..count {
        let e = ICON.get(6 + 16 * i..22 + 16 * i)?;
        if e[0] != size {
            continue;
        }
        let len = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize;
        let at = u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as usize;
        let image = ICON.get(at..at + len)?;
        let px = if size == 0 { 256 } else { size as i32 };
        // SAFETY: the image bytes outlive the call; Windows copies them.
        return unsafe { CreateIconFromResourceEx(image, true, 0x0003_0000, px, px, LR_DEFAULTCOLOR).ok() };
    }
    None
}

/// A memory DC holding every frame of the comet, one under the other.
unsafe fn sprite_dc() -> HDC {
    let frames = SPRITES.len() / (SPRITE * SPRITE * 4) as usize;
    // SAFETY: a DIB section we own, filled from the embedded frames.
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        ReleaseDC(None, screen);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: SPRITE,
                biHeight: -(SPRITE * frames as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        if let Ok(bmp) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            if !bits.is_null() {
                std::ptr::copy_nonoverlapping(SPRITES.as_ptr(), bits as *mut u8, SPRITES.len());
            }
            SelectObject(dc, HGDIOBJ(bmp.0));
        }
        dc
    }
}

/// Size the bar for its monitor's DPI and (first time) put it at the
/// bottom centre of the work area.
unsafe fn layout(bar: HWND, place: bool) {
    // SAFETY: our own windows.
    unsafe {
        let scale = GetDpiForWindow(bar) as f64 / 96.0;
        let s = |v: i32| (v as f64 * scale.max(1.0)).round() as i32;
        let font = |h: i32, weight: i32| {
            CreateFontW(
                -s(h),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                FF_DONTCARE.0 as u32,
                w!("Segoe UI"),
            )
        };
        let fonts = [
            font(22, FW_BOLD.0 as i32),
            font(14, FW_NORMAL.0 as i32),
            font(17, FW_NORMAL.0 as i32),
        ];
        let edit = with(|st| {
            for f in st.fonts {
                if !f.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(f.0));
                }
            }
            st.fonts = fonts;
            st.scale = scale.max(1.0);
            st.edit
        });
        let Some(edit) = edit else { return };
        SendMessageW(edit, WM_SETFONT, Some(WPARAM(fonts[2].0 as usize)), Some(LPARAM(1)));
        let (w, h) = (s(BAR_W), s(BAR_H));
        if place {
            let mut work = RECT::default();
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut work as *mut _ as *mut _),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
            let x = work.left + (work.right - work.left - w) / 2;
            let y = work.bottom - h - s(28);
            let _ = MoveWindow(bar, x, y, w, h, true);
        } else {
            let mut r = RECT::default();
            let _ = GetWindowRect(bar, &mut r);
            let _ = MoveWindow(bar, r.left, r.top, w, h, true);
        }
        let field = field_rect(scale.max(1.0));
        let pad = s(12);
        let inner_h = s(24);
        let _ = MoveWindow(
            edit,
            field.left + pad,
            field.top + (field.bottom - field.top - inner_h) / 2,
            field.right - field.left - 2 * pad - s(40),
            inner_h,
            true,
        );
    }
}

fn field_rect(scale: f64) -> RECT {
    let s = |v: i32| (v as f64 * scale).round() as i32;
    RECT {
        left: s(18),
        top: s(76),
        right: s(BAR_W - 18),
        bottom: s(BAR_H - 16),
    }
}

fn close_rect(scale: f64) -> RECT {
    let s = |v: i32| (v as f64 * scale).round() as i32;
    RECT {
        left: s(BAR_W - 44),
        top: s(10),
        right: s(BAR_W - 14),
        bottom: s(40),
    }
}

/// The mic button, at the right end of the task field.
fn mic_rect(scale: f64) -> RECT {
    let s = |v: i32| (v as f64 * scale).round() as i32;
    let f = field_rect(scale);
    let size = f.bottom - f.top - s(8);
    RECT {
        left: f.right - s(4) - size,
        top: f.top + s(4),
        right: f.right - s(4),
        bottom: f.bottom - s(4),
    }
}

/// The Act switch, left of the close button.
fn act_rect(scale: f64) -> RECT {
    let s = |v: i32| (v as f64 * scale).round() as i32;
    RECT {
        left: s(BAR_W - 150),
        top: s(12),
        right: s(BAR_W - 50),
        bottom: s(38),
    }
}

const READY_PREVIEW: &str = "Preview: VYOM shows where it would click. Turn on Act to let it click and type.";
const READY_ACT: &str = "Act is on: VYOM clicks, types and opens apps. Esc twice stops it at any time.";

/// Turn Act on (after the user agrees, once per run of the app) or off.
fn toggle_act() {
    let Some((bar, act, consented, running)) = with(|st| (st.bar, st.act, st.consented, st.running)) else {
        return;
    };
    if running {
        set_status(
            "VYOM is busy with a task.",
            "Change Act when it is done. Esc twice stops it.",
            false,
        );
        return;
    }
    if !act && !consented {
        let text: Vec<u16> = "Let VYOM act on this computer?\n\n\
             With Act on, VYOM moves your mouse, clicks, types and opens apps to do your tasks.\n\n\
             - Press Esc twice at any time to stop it.\n\
             - Moving your mouse or typing takes over from VYOM.\n\
             - VYOM asks before sending, deleting, buying or entering passwords.\n\n\
             Turn Act on?"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        // SAFETY: a modal message box owned by our bar.
        let answer = unsafe {
            MessageBoxW(
                Some(bar),
                PCWSTR(text.as_ptr()),
                w!("VYOM: Act"),
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
            )
        };
        if answer != IDYES {
            return;
        }
        with(|st| st.consented = true);
    }
    let on = !act;
    with(|st| st.act = on);
    log(if on { "act: on" } else { "act: off" });
    let status = if on { "Act is on." } else { "Preview mode." };
    set_status(status, if on { READY_ACT } else { READY_PREVIEW }, false);
}

/// While VYOM acts, its bar lets clicks through and dims, so VYOM's own
/// clicks never land on it; afterwards it is solid again.
fn click_through(bar: HWND, on: bool) {
    // SAFETY: our own window's extended style.
    unsafe {
        let ex = GetWindowLongPtrW(bar, GWL_EXSTYLE);
        let flags = (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as isize;
        if on {
            SetWindowLongPtrW(bar, GWL_EXSTYLE, ex | flags);
            let _ = SetLayeredWindowAttributes(bar, COLORREF(0), 200, LWA_ALPHA);
        } else {
            SetWindowLongPtrW(bar, GWL_EXSTYLE, ex & !flags);
            let _ = InvalidateRect(Some(bar), None, true);
        }
    }
}

fn inside(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn set_status(status: &str, detail: &str, error: bool) {
    let bar = with(|st| {
        st.status = status.into();
        st.detail = detail.into();
        st.error = error;
        st.bar
    });
    if let Some(bar) = bar {
        // SAFETY: our own window.
        unsafe {
            let _ = InvalidateRect(Some(bar), None, false);
        }
    }
}

fn submit() {
    let Some((edit, brain, running)) = with(|st| (st.edit, st.brain == BrainState::Ready, st.running)) else {
        return;
    };
    // SAFETY: our own edit control; the buffer outlives the call.
    let text = unsafe {
        let n = GetWindowTextLengthW(edit).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(edit, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..got]).trim().to_string()
    };
    if text.is_empty() || !can_start(running, brain) {
        return;
    }
    // SAFETY: our own edit control.
    unsafe {
        let _ = SetWindowTextW(edit, w!(""));
    }
    begin(Request::Text(text.clone()), format!("“{text}”"));
}

/// Whether a new request may start now; says why not.
fn can_start(running: bool, brain: bool) -> bool {
    if running {
        set_status("VYOM is busy with a task.", "Press Esc twice to stop it.", false);
        return false;
    }
    if !brain {
        set_status(
            "The brain is not ready yet.",
            "Wait for it to start, then try again.",
            true,
        );
        return false;
    }
    true
}

/// Push to talk: the first press starts recording, the second sends it.
fn toggle_mic() {
    let Some((bar, brain, running, listening)) = with(|st| {
        (
            st.bar,
            st.brain == BrainState::Ready,
            st.running,
            st.listening.is_some(),
        )
    }) else {
        return;
    };
    // SAFETY: shows our own bar if it was minimized.
    unsafe {
        if IsIconic(bar).as_bool() {
            let _ = ShowWindow(bar, SW_SHOWNOACTIVATE);
        }
    }
    if listening {
        stop_listening();
        return;
    }
    if !can_start(running, brain) {
        return;
    }
    let id = with(|st| {
        st.listens += 1;
        st.listens
    })
    .unwrap_or(0);
    // The recording measures the voice for the orb, and is the fallback.
    let rec = match win::mic::Recorder::start() {
        Ok(rec) => Some(rec),
        Err(e) => {
            log(&format!("voice: {e}"));
            None
        }
    };
    let dictation = match win::speech::Dictation::start(move |heard| post(UiEvent::Heard(id, heard))) {
        Ok(d) => Some(d),
        Err(e) => {
            log(&format!("voice: {e}"));
            None
        }
    };
    if rec.is_none() && dictation.is_none() {
        set_status(
            "Cannot use the microphone.",
            "Check Settings > Privacy & security > Microphone.",
            true,
        );
        return;
    }
    let cloud_only = dictation.is_none();
    with(|st| {
        st.listening = Some(Listening {
            id,
            dictation,
            rec,
            heard: String::new(),
            partial: String::new(),
            began: Instant::now(),
            last: None,
            stopping: None,
        })
    });
    if cloud_only {
        set_status(
            "🎤 Listening…",
            "Say your task, then press Ctrl+Shift+Space or click the mic to send.",
            false,
        );
    } else {
        set_status(
            "🎤 Listening… speak now",
            "Just talk. VYOM sends it when you pause (or click the mic).",
            false,
        );
    }
}

/// The mic was pressed again, or the speaker paused: finish listening.
fn stop_listening() {
    let Some(cloud) = with(|st| match st.listening.as_mut() {
        Some(l) if l.dictation.is_some() => {
            if l.stopping.is_none() {
                l.stopping = Some(Instant::now());
                if let Some(d) = &l.dictation {
                    d.stop();
                }
            }
            false
        }
        Some(_) => true,
        None => false,
    }) else {
        return;
    };
    if cloud {
        send_recording();
    } else {
        let words = with(|st| st.listening.as_ref().map(|l| l.words()).unwrap_or_default()).unwrap_or_default();
        set_status("🎤 Got it…", &words, false);
    }
}

/// Without Windows speech: send the recording to the brain to transcribe.
fn send_recording() {
    let Some(Some(listening)) = with(|st| st.listening.take()) else {
        return;
    };
    let Some(rec) = listening.rec else {
        set_status("I didn't hear anything.", "Press Ctrl+Shift+Space and speak.", false);
        return;
    };
    match rec.finish() {
        // Less than about a third of a second: a tap, not speech.
        Ok(pcm) if pcm.len() < (win::mic::RATE as usize * 2) / 3 => {
            set_status(
                "I didn't hear anything.",
                "Press Ctrl+Shift+Space, speak, then press it again.",
                false,
            );
        }
        Ok(pcm) => {
            log(&format!(
                "voice: {} ms, sent to the brain",
                pcm.len() * 1000 / (win::mic::RATE as usize * 2)
            ));
            begin(Request::Audio(pcm), "🎤 Heard you.".into());
        }
        Err(e) => {
            log(&format!("voice: {e}"));
            set_status("The microphone stopped.", &first_line(&e), true);
        }
    }
}

/// Windows speech is done: send what it heard as the task.
fn finish_listening() {
    let Some(Some(listening)) = with(|st| st.listening.take()) else {
        return;
    };
    let text = listening.words().trim().to_string();
    // Stops the recording; its audio is not needed.
    drop(listening);
    if text.is_empty() {
        set_status(
            "I didn't hear anything.",
            "Press Ctrl+Shift+Space (or the mic) and speak.",
            false,
        );
        return;
    }
    log(&format!("voice (Windows speech): {text}"));
    begin(Request::Text(text.clone()), format!("🎤 “{}”", short(&text, 60)));
}

/// What Windows speech said, for the listening session `id`.
fn heard(id: u64, heard: win::speech::Heard) {
    use win::speech::Heard;
    let Some(Some(current)) = with(|st| st.listening.as_ref().map(|l| l.id == id && l.dictation.is_some())) else {
        return;
    };
    if !current {
        return;
    }
    match heard {
        Heard::Partial(text) => {
            let words = with(|st| {
                let l = st.listening.as_mut()?;
                l.partial = text;
                l.last = Some(Instant::now());
                Some(l.words())
            })
            .flatten()
            .unwrap_or_default();
            set_status("🎤 Listening…", &words, false);
        }
        Heard::Final(text) => {
            let words = with(|st| {
                let l = st.listening.as_mut()?;
                if !l.heard.is_empty() {
                    l.heard.push(' ');
                }
                l.heard.push_str(&text);
                l.partial.clear();
                l.last = Some(Instant::now());
                Some(l.words())
            })
            .flatten()
            .unwrap_or_default();
            set_status("🎤 Listening…", &words, false);
        }
        Heard::Ended(Ok(())) => finish_listening(),
        Heard::Ended(Err(e)) => {
            log(&format!("voice: {e}"));
            let (words, has_rec) = with(|st| {
                st.listening
                    .as_mut()
                    .map(|l| {
                        l.dictation = None;
                        (l.words(), l.rec.is_some())
                    })
                    .unwrap_or_default()
            })
            .unwrap_or_default();
            if !words.trim().is_empty() {
                // It heard something before it stopped: use that.
                finish_listening();
            } else if has_rec {
                // Keep recording: the brain's speech service can still take it.
                set_status(
                    "🎤 Listening (cloud speech)…",
                    &format!("{e} Or speak now and click the mic to send."),
                    true,
                );
            } else {
                with(|st| st.listening = None);
                set_status("Voice is not available.", &e, true);
            }
        }
    }
}

/// While listening with Windows speech: send when the speaker pauses.
fn listen_tick() {
    let Some(Some((stop, give_up))) = with(|st| {
        let l = st.listening.as_ref()?;
        l.dictation.as_ref()?;
        let now = Instant::now();
        if let Some(asked) = l.stopping {
            // Windows did not answer the stop: go with what it heard.
            return Some((false, now.duration_since(asked) > Duration::from_secs(4)));
        }
        let quiet = now.duration_since(l.last.unwrap_or(l.began));
        let stop = if !l.heard.is_empty() {
            quiet > PAUSE_TO_SEND
        } else if !l.partial.is_empty() {
            quiet > Duration::from_secs(3)
        } else {
            quiet > Duration::from_secs(12)
        };
        Some((stop, false))
    }) else {
        return;
    };
    if give_up {
        finish_listening();
    } else if stop {
        stop_listening();
    }
}

/// `text` cut to `max` characters.
fn short(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// Animate the listening orb above the bar.
fn orb_tick() {
    let Some(Some(job)) = with(|st| {
        let now = Instant::now();
        let dt = now.duration_since(st.orb_drawn);
        // 30 frames a second is smooth enough and spares the CPU.
        if dt < Duration::from_millis(30) {
            return None;
        }
        st.orb_drawn = now;
        let on = st.listening.is_some();
        let level = st
            .listening
            .as_ref()
            .and_then(|l| l.rec.as_ref())
            .map(|r| r.level())
            .unwrap_or(0.0);
        st.orb.step(dt.as_secs_f32(), level, on);
        if !st.orb.visible() {
            if st.orb_shown {
                st.orb_shown = false;
                // SAFETY: hides our own window.
                unsafe {
                    let _ = ShowWindow(st.orb_win, SW_HIDE);
                }
            }
            return None;
        }
        let px = (ORB as f64 * st.scale).round() as i32;
        if px != st.orb_px || st.orb_dc.is_invalid() {
            // SAFETY: a DIB section we own, replacing the old one.
            unsafe {
                if !st.orb_dc.is_invalid() {
                    let _ = DeleteDC(st.orb_dc);
                }
                let (dc, bits) = pixels(px);
                st.orb_dc = dc;
                st.orb_bits = bits as usize;
            }
            st.orb_px = px;
        }
        if st.orb_bits == 0 {
            return None;
        }
        // SAFETY: the DIB section holds px * px * 4 bytes, ours alone.
        let buf = unsafe { std::slice::from_raw_parts_mut(st.orb_bits as *mut u8, (px * px * 4) as usize) };
        st.orb.draw(buf, px as usize);
        let first = !st.orb_shown;
        st.orb_shown = true;
        Some((st.bar, st.orb_win, st.orb_dc, px, first))
    }) else {
        return;
    };
    let (bar, win, dc, px, first) = job;
    // SAFETY: our own windows and DC.
    unsafe {
        let mut r = RECT::default();
        let _ = GetWindowRect(bar, &mut r);
        // Centred on the bar, sitting on its top edge.
        let x = r.left + (r.right - r.left - px) / 2;
        let y = (r.top - px + px / 8).max(0);
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            win,
            None,
            Some(&POINT { x, y }),
            Some(&SIZE { cx: px, cy: px }),
            Some(dc),
            Some(&POINT { x: 0, y: 0 }),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        if first {
            let _ = ShowWindow(win, SW_SHOWNOACTIVATE);
        }
        let _ = SetWindowPos(
            win,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// Yes or No from the user before VYOM sends, deletes or buys something.
/// Runs on the task's thread; the window that was in front gets the focus
/// back afterwards, so the next key goes where it should.
fn ask_user(summary: &str) -> bool {
    log(&format!("confirm: {summary}"));
    let text: Vec<u16> = format!("VYOM wants to do this:\n\n{summary}\n\nAllow it? (No if you are not sure.)")
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: a modal message box with our own strings; a stale handle just fails.
    unsafe {
        let front = GetForegroundWindow();
        let answer = MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            w!("VYOM: allow this?"),
            MB_YESNO | MB_ICONQUESTION | MB_TOPMOST | MB_SETFOREGROUND | MB_DEFBUTTON2,
        );
        if !front.is_invalid() {
            let _ = SetForegroundWindow(front);
        }
        let yes = answer == IDYES;
        log(&format!("confirm: {}", if yes { "yes" } else { "no" }));
        yes
    }
}

/// A memory DC holding a `px` x `px` top-down 32-bit DIB, and its pixels.
unsafe fn pixels(px: i32) -> (HDC, *mut core::ffi::c_void) {
    // SAFETY: a DIB section we own.
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        ReleaseDC(None, screen);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: px,
                biHeight: -px,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bmp) if !bits.is_null() => {
                SelectObject(dc, HGDIOBJ(bmp.0));
                (dc, bits)
            }
            _ => (dc, std::ptr::null_mut()),
        }
    }
}

/// Start a request on its own thread, in preview or (with Act on) drive mode.
fn begin(request: Request, shown: String) {
    let (bar, act, front) = with(|st| {
        st.running = true;
        st.points.clear();
        (st.bar, st.act, st.last_front)
    })
    .unwrap_or_default();
    set_status(&shown, "Thinking… Press Esc twice to stop.", false);
    let mode = if act { "act" } else { "preview" };
    match &request {
        Request::Text(text) => log(&format!("task ({mode}): {text}")),
        Request::Audio(_) => log(&format!("task ({mode}): spoken")),
    }
    if act {
        // VYOM's keys go to the window you were using, not to this bar.
        click_through(bar, true);
        // SAFETY: plain window calls; a stale handle just fails.
        unsafe {
            if front != 0 {
                let _ = SetForegroundWindow(HWND(front as *mut _));
            }
        }
    }
    std::thread::spawn(move || post(UiEvent::Done(run_task(request, act))));
}

/// One task, on its own thread: preview (dry-run), or drive mode when the
/// user turned Act on and agreed to it.
fn run_task(request: Request, act: bool) -> Result<String, String> {
    win::init()?;
    let mut a = runner::parse_args(&["--seconds".into(), TASK_SECONDS.into()])?;
    match request {
        Request::Text(text) => a.text = Some(text),
        Request::Audio(pcm) => a.audio = Some(pcm),
    }
    let token = OWNER_TOKEN.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(token) = token {
        a.owner = Some((token, random_secret()?));
    }
    if act {
        if a.owner.is_none() {
            return Err(
                "Act needs VYOM's own brain, but another VYOM brain is running (for example from \
                        vyom-brain.cmd). Close it, then close and reopen VYOM."
                    .into(),
            );
        }
        a.mode = vyom_client_core::protocol::Mode::Drive;
        a.drive_consent = true;
    }
    let backends = win::backends(None, false)?;
    let monitor = win::monitor::Monitor::start()?;
    let hooks = RunHooks {
        target: FAKE_TARGET,
        user_events: Box::new(move || monitor.drain()),
        // Sending, deleting, buying: VYOM asks you first, and does it on Yes.
        ask: Some(Box::new(ask_user)),
    };
    let observer: Observer = Box::new(|p| post(UiEvent::Progress(p)));
    let mut said = Vec::new();
    let mut failed = 0;
    let mut stopped = false;
    let result = runner::run_with_progress(CLIENT_NAME, &a, backends, hooks, Some(observer), |line| {
        log(&line);
        if let Some(s) = line.strip_prefix("say: ") {
            said.push(s.to_string());
        } else if line.contains(" ok=false") {
            failed += 1;
        } else if line.starts_with("stopped:") {
            stopped = true;
        }
    });
    if stopped {
        return Ok("Stopped (Esc twice).".into());
    }
    match result {
        Ok(()) => {
            let mut summary = said.last().cloned().unwrap_or_else(|| "Done.".into());
            if failed > 0 {
                summary.push_str(&format!(" ({failed} step(s) could not be planned.)"));
            }
            Ok(summary)
        }
        Err(e) => {
            let why = BRAIN
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_mut()
                .and_then(|b| b.exited());
            Err(match why {
                Some(why) => format!("{e}\n{why}"),
                None => explain(e),
            })
        }
    }
}

fn first_line(s: &str) -> String {
    s.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().to_string()
}

fn drain_inbox() {
    let events: Vec<UiEvent> = INBOX.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
    for e in events {
        match e {
            UiEvent::BrainReady(Ok(notes)) => {
                with(|st| st.brain = BrainState::Ready);
                let detail = notes
                    .first()
                    .map(|n| n.trim_start_matches("note:").trim().to_string())
                    .unwrap_or_else(|| READY_PREVIEW.into());
                set_status("Ready. What should VYOM do?", &detail, false);
            }
            UiEvent::BrainReady(Err(e)) => {
                log(&format!("brain: {e}"));
                with(|st| st.brain = BrainState::Failed);
                set_status(
                    "The VYOM brain did not start.",
                    &format!("{} (full log: %TEMP%\\vyom-app.log)", first_line(&e)),
                    true,
                );
            }
            UiEvent::Progress(Progress::Point { x, y }) => {
                with(|st| st.points.push_back((x, y)));
            }
            UiEvent::Progress(Progress::Say(text)) => {
                let status = with(|st| st.status.clone()).unwrap_or_default();
                set_status(&status, &text, false);
            }
            UiEvent::Progress(Progress::Label(label)) => {
                let status = with(|st| st.status.clone()).unwrap_or_default();
                let detail = match label.as_str() {
                    "Thinking" => "Thinking…".to_string(),
                    "Working" => "Working… Press Esc twice to stop.".to_string(),
                    other => format!("{other}…"),
                };
                if with(|st| st.running).unwrap_or(false) {
                    set_status(&status, &detail, false);
                }
            }
            UiEvent::Heard(id, h) => heard(id, h),
            UiEvent::Done(result) => {
                if let Some(bar) = with(|st| {
                    st.running = false;
                    st.bar
                }) {
                    click_through(bar, false);
                }
                match result {
                    Ok(summary) => {
                        log(&format!("done: {summary}"));
                        set_status("Done. What next?", &summary, false);
                    }
                    Err(e) => {
                        log(&format!("error: {e}"));
                        // The brain's own lines say what led up to it.
                        if let Some(b) = BRAIN.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
                            for line in b.recent(25) {
                                log(&format!("brain: {line}"));
                            }
                        }
                        set_status(
                            "That did not work.",
                            &format!("{} (full log: %TEMP%\\vyom-app.log)", first_line(&e)),
                            true,
                        );
                    }
                }
            }
        }
    }
}

/// One animation step of the comet: follow the pointer, or fly to the next
/// planned point and rest there a moment.
fn tick() {
    let Some((overlay, sprite_dc, pos, frame)) = with(|st| {
        // SAFETY: reads which window is in front.
        let front = unsafe { GetForegroundWindow() };
        if !front.is_invalid() && front != st.bar && front != st.overlay {
            st.last_front = front.0 as isize;
        }
        let now = Instant::now();
        let s = st.scale;
        let busy = st.running || st.listening.is_some();
        if busy && now.duration_since(st.last_frame) >= Duration::from_millis(70) {
            st.frame = st.frame % ORBIT_FRAMES + 1;
            st.last_frame = now;
        } else if !busy {
            st.frame = 0;
        }
        if let Some(f) = &st.flight {
            let t = (now.duration_since(f.start).as_secs_f64() / 0.45).min(1.0);
            let e = 1.0 - (1.0 - t).powi(3);
            st.pos = (f.from.0 + (f.to.0 - f.from.0) * e, f.from.1 + (f.to.1 - f.from.1) * e);
            if t >= 1.0 {
                st.flight = None;
                st.hold_until = Some(now + Duration::from_millis(1100));
            }
        } else if st.hold_until.is_some_and(|h| now < h) {
            // Resting on the point it would click.
        } else if let Some(to) = st.points.pop_front() {
            st.hold_until = None;
            st.flight = Some(Flight {
                from: st.pos,
                to,
                start: now,
            });
        } else {
            st.hold_until = None;
            let mut p = POINT::default();
            // SAFETY: reads the pointer position.
            unsafe {
                let _ = GetCursorPos(&mut p);
            }
            let goal = (p.x as f64 + 18.0 * s, p.y as f64 + 20.0 * s);
            st.pos.0 += (goal.0 - st.pos.0) * 0.22;
            st.pos.1 += (goal.1 - st.pos.1) * 0.22;
        }
        (st.overlay, st.sprite_dc, st.pos, st.frame)
    }) else {
        return;
    };
    let dst = POINT {
        x: (pos.0 - TIP).round() as i32,
        y: (pos.1 - TIP).round() as i32,
    };
    let size = SIZE { cx: SPRITE, cy: SPRITE };
    let src = POINT {
        x: 0,
        y: SPRITE * frame as i32,
    };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    // SAFETY: our own layered window and sprite DC.
    unsafe {
        let _ = UpdateLayeredWindow(
            overlay,
            None,
            Some(&dst),
            Some(&size),
            Some(sprite_dc),
            Some(&src),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        // Stay above windows that became topmost after us.
        let _ = SetWindowPos(
            overlay,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

unsafe fn paint(bar: HWND) {
    // SAFETY: painting our own window between BeginPaint and EndPaint.
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(bar, &mut ps);
        let Some((scale, status, detail, error, sprite_dc, fonts, frame, act, recording)) = with(|st| {
            (
                st.scale,
                st.status.clone(),
                st.detail.clone(),
                st.error,
                st.sprite_dc,
                st.fonts,
                st.frame,
                st.act,
                st.listening.is_some(),
            )
        }) else {
            let _ = EndPaint(bar, &ps);
            return;
        };
        let s = |v: i32| (v as f64 * scale).round() as i32;
        let mut client = RECT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(bar, &mut client);
        let (w, h) = (client.right, client.bottom);
        // Draw off screen, then copy: no flicker.
        let dc = CreateCompatibleDC(Some(hdc));
        let bmp = CreateCompatibleBitmap(hdc, w, h);
        let old = SelectObject(dc, HGDIOBJ(bmp.0));

        let bg = CreateSolidBrush(COLORREF(BG));
        FillRect(dc, &client, bg);
        let _ = DeleteObject(HGDIOBJ(bg.0));
        // A thin accent line along the top.
        let accent = CreateSolidBrush(COLORREF(ACCENT));
        FillRect(
            dc,
            &RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: s(3),
            },
            accent,
        );
        let _ = DeleteObject(HGDIOBJ(accent.0));

        // The comet, as the app's mark.
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = AlphaBlend(
            dc,
            s(16),
            s(12),
            s(52),
            s(52),
            sprite_dc,
            0,
            SPRITE * frame as i32,
            SPRITE,
            SPRITE,
            blend,
        );

        SetBkMode(dc, TRANSPARENT);
        let text = |font: HFONT, color: u32, rect: RECT, s: &str| {
            SelectObject(dc, HGDIOBJ(font.0));
            SetTextColor(dc, COLORREF(color));
            let mut buf: Vec<u16> = s.encode_utf16().collect();
            let mut r = rect;
            DrawTextW(
                dc,
                &mut buf,
                &mut r,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
        };
        text(
            fonts[0],
            TEXT,
            RECT {
                left: s(78),
                top: s(10),
                right: s(160),
                bottom: s(38),
            },
            "VYOM",
        );
        text(
            fonts[1],
            CYAN,
            RECT {
                left: s(160),
                top: s(12),
                right: w - s(160),
                bottom: s(38),
            },
            &status,
        );
        text(
            fonts[1],
            if error { RED } else { DIM },
            RECT {
                left: s(78),
                top: s(38),
                right: w - s(20),
                bottom: s(64),
            },
            &detail,
        );
        // The Act switch: a pill, filled when on.
        let pill = act_rect(scale);
        let (fill_c, pen_c, label, label_c) = if act {
            (ACCENT, CYAN, "●  Act: ON", TEXT)
        } else {
            (FIELD, DIM, "○  Act: OFF", DIM)
        };
        let fill = CreateSolidBrush(COLORREF(fill_c));
        let pen = CreatePen(PS_SOLID, s(1).max(1), COLORREF(pen_c));
        let ob = SelectObject(dc, HGDIOBJ(fill.0));
        let op = SelectObject(dc, HGDIOBJ(pen.0));
        let _ = RoundRect(dc, pill.left, pill.top, pill.right, pill.bottom, s(24), s(24));
        SelectObject(dc, ob);
        SelectObject(dc, op);
        let _ = DeleteObject(HGDIOBJ(fill.0));
        let _ = DeleteObject(HGDIOBJ(pen.0));
        text(
            fonts[1],
            label_c,
            RECT {
                left: pill.left + s(12),
                ..pill
            },
            label,
        );
        // Close.
        text(fonts[2], DIM, close_rect(scale), "    ✕");

        // The task field.
        let field = field_rect(scale);
        let fill = CreateSolidBrush(COLORREF(FIELD));
        let pen = CreatePen(PS_SOLID, s(1).max(1), COLORREF(ACCENT));
        let old_brush = SelectObject(dc, HGDIOBJ(fill.0));
        let old_pen = SelectObject(dc, HGDIOBJ(pen.0));
        let _ = RoundRect(dc, field.left, field.top, field.right, field.bottom, s(14), s(14));
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
        let _ = DeleteObject(HGDIOBJ(fill.0));
        let _ = DeleteObject(HGDIOBJ(pen.0));

        // The mic: red while listening.
        let mic = mic_rect(scale);
        let (mic_fill, mic_pen) = if recording { (RED, RED) } else { (BG, ACCENT) };
        let fill = CreateSolidBrush(COLORREF(mic_fill));
        let pen = CreatePen(PS_SOLID, s(1).max(1), COLORREF(mic_pen));
        let ob = SelectObject(dc, HGDIOBJ(fill.0));
        let op = SelectObject(dc, HGDIOBJ(pen.0));
        let _ = Ellipse(dc, mic.left, mic.top, mic.right, mic.bottom);
        SelectObject(dc, ob);
        SelectObject(dc, op);
        let _ = DeleteObject(HGDIOBJ(fill.0));
        let _ = DeleteObject(HGDIOBJ(pen.0));
        SelectObject(dc, HGDIOBJ(fonts[2].0));
        SetTextColor(dc, COLORREF(TEXT));
        let mut glyph: Vec<u16> = "🎤".encode_utf16().collect();
        let mut r = mic;
        DrawTextW(
            dc,
            &mut glyph,
            &mut r,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );

        let _ = BitBlt(hdc, 0, 0, w, h, Some(dc), 0, 0, SRCCOPY);
        SelectObject(dc, old);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(dc);
        let _ = EndPaint(bar, &ps);
    }
}

extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: default handling for the cursor window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

extern "system" fn bar_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: messages for our own bar window.
    unsafe {
        match msg {
            WM_PAINT => {
                paint(hwnd);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_TIMER => {
                tick();
                listen_tick();
                orb_tick();
                // The mark's moon turns while a task runs.
                if with(|st| st.running || st.listening.is_some()).unwrap_or(false) && !IsIconic(hwnd).as_bool() {
                    let scale = with(|st| st.scale).unwrap_or(1.0);
                    let s = |v: i32| (v as f64 * scale).round() as i32;
                    let mark = RECT {
                        left: s(16),
                        top: s(12),
                        right: s(68),
                        bottom: s(64),
                    };
                    let _ = InvalidateRect(Some(hwnd), Some(&mark), false);
                }
                LRESULT(0)
            }
            WM_HOTKEY if wparam.0 == HOTKEY_TALK as usize => {
                toggle_mic();
                LRESULT(0)
            }
            WM_INBOX => {
                drain_inbox();
                LRESULT(0)
            }
            WM_NCHITTEST => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut r = RECT::default();
                let _ = GetWindowRect(hwnd, &mut r);
                let scale = with(|st| st.scale).unwrap_or(1.0);
                if inside(&close_rect(scale), x - r.left, y - r.top)
                    || inside(&act_rect(scale), x - r.left, y - r.top)
                    || inside(&mic_rect(scale), x - r.left, y - r.top)
                {
                    LRESULT(HTCLIENT as isize)
                } else {
                    // Drag the bar from anywhere else.
                    LRESULT(HTCAPTION as isize)
                }
            }
            WM_LBUTTONUP => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let scale = with(|st| st.scale).unwrap_or(1.0);
                if inside(&close_rect(scale), x, y) {
                    let _ = DestroyWindow(hwnd);
                } else if inside(&act_rect(scale), x, y) {
                    toggle_act();
                } else if inside(&mic_rect(scale), x, y) {
                    toggle_mic();
                }
                LRESULT(0)
            }
            WM_CTLCOLOREDIT => {
                let dc = HDC(wparam.0 as *mut _);
                SetTextColor(dc, COLORREF(TEXT));
                SetBkColor(dc, COLORREF(FIELD));
                LRESULT(with(|st| st.field_brush.0 as isize).unwrap_or(0))
            }
            WM_DPICHANGED => {
                layout(hwnd, false);
                let _ = InvalidateRect(Some(hwnd), None, true);
                LRESULT(0)
            }
            WM_DESTROY => {
                let windows = with(|st| {
                    // Ends a listening session still going.
                    st.listening = None;
                    (st.overlay, st.orb_win)
                });
                if let Some((overlay, orb)) = windows {
                    let _ = DestroyWindow(overlay);
                    let _ = DestroyWindow(orb);
                }
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
