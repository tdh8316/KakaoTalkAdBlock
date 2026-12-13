//! One worker owns the process handle and the reverse-ordered change journal.
mod controller;
#[cfg(test)]
mod fixture;

pub(super) use controller::Controller;

use std::time::Instant;

use windows::{
    Win32::Foundation::E_FAIL,
    core::{Error, Result},
};

use super::{
    actions::{self, Journal},
    events,
    process::{self, Process},
    window,
};
use crate::cosmetic::{
    detector::{Banner, Detection, Detector},
    discovery::{Image, Observation, ProcessInfo},
    profiles::Class,
    scheduler::Scheduler,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Status {
    Disabled,
    Waiting,
    Checking,
    Watching,
    Unconfirmed,
    Applied,
    Paused,
    Restoring,
    Unsupported,
    Error(String),
}

fn error(message: &str) -> Error {
    Error::new(E_FAIL, message)
}

fn find_target() -> Result<Option<Process>> {
    let (processes, _) = process::discover()?;
    let mut matches = processes
        .into_iter()
        .filter(|p| p.info.image == Image::KakaoTalk);
    let process = matches.next();
    if matches.next().is_some() {
        return Err(error(
            "카카오톡 프로세스가 여러 개여서 대상을 결정할 수 없습니다.",
        ));
    }
    Ok(process)
}

fn restore(journal: &mut Journal<'_>) -> Result<()> {
    journal.restore().map_err(restore_error)
}

fn restore_error(e: Error) -> Error {
    error(&format!(
        "복원 실패 · {e} 필요하면 카카오톡을 다시 실행하세요."
    ))
}

fn capture(process: &Process) -> Result<Observation> {
    let mut scan = Observation::default();
    window::scan(std::slice::from_ref(process), &mut scan)?;
    Ok(scan)
}

fn fits_client(banner: &Banner) -> bool {
    actions::client_contains(
        banner.main.id,
        &[banner.content.rect, banner.slot.rect, banner.popup.rect],
    )
}

fn check(info: ProcessInfo, scan: &Observation) -> std::result::Result<Banner, Status> {
    if scan.skipped_windows != 0 {
        return Err(Status::Unconfirmed);
    }
    let detector = Detector::for_checked_image(info, &scan.windows);
    let Some(banner) = detector.banner() else {
        let ambiguous = scan.windows.iter().any(|w| {
            w.process == info.key
                && w.visible
                && (Class::identify(&w.class) == Class::Qt6
                    || ((w.title.is_ad_hint() || w.class == "Chrome_WidgetWin_0")
                        && detector.detect(w.id) == Detection::SuspectedAd))
        });
        return Err(if ambiguous {
            Status::Unconfirmed
        } else {
            Status::Watching
        });
    };
    (detector.detect(banner.browser) == Detection::ConfirmedAd && fits_client(banner))
        .then(|| banner.clone())
        .ok_or(Status::Unconfirmed)
}

fn stable_after_apply(info: ProcessInfo, banner: &Banner, scan: Observation) -> bool {
    scan.skipped_windows == 0 && fits_client(banner) && banner.matches_applied(info, scan.windows)
}

fn apply_banner(
    journal: &mut Journal<'_>,
    banner: &Banner,
    cancelled: impl Fn() -> bool,
) -> Result<bool> {
    for target in [&banner.popup, &banner.slot] {
        if cancelled() {
            return Ok(false);
        }
        journal.hide(target)?;
    }
    if cancelled() {
        return Ok(false);
    }
    if banner.expands_list() {
        journal.expand(&banner.content, banner.slot.rect.bottom)?;
    }
    Ok(true)
}

fn monitor(
    process: &Process,
    journal: &mut Journal<'_>,
    hook: &events::Registration,
    request: &controller::Activation<'_>,
) -> Result<()> {
    let mut schedule = Scheduler::new(Instant::now());
    let mut active: Option<Banner> = None;
    let mut previous = None;
    let mut initial = true;
    request.report(Status::Watching);
    while !request.cancelled() && process.is_running() {
        let now = Instant::now();
        let wait = schedule.remaining(now);
        if !wait.is_zero() {
            if hook.wait(wait)? {
                schedule.notify(Instant::now());
            }
            continue;
        }
        schedule.scanned(now);
        if let Some(banner) = &active {
            // A hidden or minimized owner also changes its children's effective
            // visibility. Keep the journal until the same owner is visible.
            if journal.owner_paused(&banner.main) {
                request.report(Status::Paused);
                continue;
            }
            if journal.intact(banner.expands_list())
                && stable_after_apply(process.info, banner, capture(process)?)
            {
                request.report(Status::Applied);
                continue;
            }
            request.report(Status::Restoring);
            if journal
                .restore_visible(&banner.main)
                .map_err(restore_error)?
                == actions::Restore::Paused
            {
                request.report(Status::Paused);
                continue;
            }
            request.report(Status::Watching);
            active = None;
            previous = None;
            schedule.notify(Instant::now());
            continue;
        }
        let scan = capture(process)?;
        // We hold the session's filter lease and have made no changes yet.
        // An existing marker may outlive a crashed instance. Never adopt it.
        if initial {
            if actions::has_markers(&scan.windows) {
                return Err(error(
                    "이전 실행에서 변경한 창이 남아 있습니다. 작업을 저장한 뒤 카카오톡을 완전히 종료하고 다시 실행해 주세요.",
                ));
            }
            initial = scan.skipped_windows != 0;
        }
        let banner = match check(process.info, &scan) {
            Ok(banner) => banner,
            Err(status) => {
                request.report(status);
                previous = None;
                continue;
            }
        };
        // A partial layout during a resize must not authorize changes.
        if previous.as_ref() != Some(&banner) {
            previous = Some(banner);
            schedule.notify(now);
            continue;
        }
        if !apply_banner(journal, &banner, || request.cancelled())? {
            break;
        }
        if !journal.intact(banner.expands_list())
            || !stable_after_apply(process.info, &banner, capture(process)?)
        {
            if journal.owner_paused(&banner.main) {
                active = Some(banner);
                request.report(Status::Paused);
                continue;
            }
            return Err(error("배너를 숨긴 뒤 예상한 창 상태와 일치하지 않습니다."));
        }
        request.report(Status::Applied);
        active = Some(banner);
    }
    Ok(())
}
