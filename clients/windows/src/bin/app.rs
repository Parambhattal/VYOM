//! VYOM for Windows: the app the Start menu opens. A task bar at the bottom
//! of the screen and the VYOM comet cursor; see `vyom_windows::app`.

// A windowed program: no console window opens with it.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("vyom-app is the Windows app; it runs on Windows only");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() {
    if let Err(e) = vyom_windows::app::run() {
        let text: Vec<u16> = format!("VYOM could not start: {e}")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        // SAFETY: a modal message box with our own strings.
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                None,
                windows::core::PCWSTR(text.as_ptr()),
                windows::core::w!("VYOM"),
                windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
            );
        }
        std::process::exit(1);
    }
}
