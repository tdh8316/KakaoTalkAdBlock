//! Win32 boundary. The read-only observer never starts a cosmetic session.

mod actions;
mod cosmetic;
mod events;
pub mod gui;
mod instance;
mod process;
mod settings;
mod tray;
mod window;

use crate::cosmetic::discovery::Observation;
use windows::core::Result;

/// Inspect one desktop once. Process handles never leave this function.
fn observe() -> Result<Observation> {
    let (processes, skipped) = process::discover()?;
    let mut report = Observation {
        skipped_processes: skipped,
        ..Observation::default()
    };
    for process in &processes {
        report
            .checked_images
            .push((process.info, process.image_check()));
    }
    if !processes.is_empty() {
        window::scan(&processes, &mut report)?;
    }
    for process in processes {
        if process.is_running() {
            report.processes.push(process.info);
        } else {
            report.skipped_processes += 1;
            report.windows.retain(|w| w.process != process.info.key);
        }
    }
    report.marked = actions::has_markers(&report.windows);
    Ok(report)
}
