#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

#[cfg(windows)]
fn main() -> ExitCode {
    // Only the Windows login entry starts the app in the notification area.
    let mut args = std::env::args_os().skip(1);
    let tray = match args.next() {
        None => false,
        Some(arg) if arg == "--tray" && args.next().is_none() => true,
        _ => return ExitCode::from(2),
    };
    kakaotalk_adblock::win::gui::run(tray)
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    ExitCode::FAILURE
}
