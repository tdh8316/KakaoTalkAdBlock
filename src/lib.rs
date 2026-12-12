//! Window observation and opt-in filtering of the main window's bottom banner.
pub mod cosmetic;
#[cfg(windows)]
mod diagnostics;

#[cfg(windows)]
#[allow(unsafe_code)]
pub mod win;
