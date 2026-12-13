//! Reversible mutations for the verified client only. All methods run on one
//! worker, with per-monitor DPI awareness active for the journal's lifetime.
use windows::{
    Win32::{
        Foundation::{E_FAIL, HANDLE, HWND, LPARAM, POINT, RECT, WPARAM},
        Graphics::Gdi::ClientToScreen,
        UI::WindowsAndMessaging::{
            GetClientRect, GetPropW, IsIconic, IsWindow, RemovePropW, SMTO_ABORTIFHUNG, SMTO_BLOCK,
            SMTO_ERRORONEXIT, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
            SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageTimeoutW, SetPropW, SetWindowPos,
            WM_NULL,
        },
    },
    core::{Error, PCWSTR, Result, w},
};

use super::{
    process::Process,
    window::{self, own_visibility},
};
use crate::cosmetic::{
    discovery::{Relation, WindowId, WindowSnapshot},
    geometry::Rect,
    profiles::aligned_bottom,
};

#[cfg(test)]
mod fixture;

const MARKER: PCWSTR = w!("KakaoTalkAdBlock.temporary.v1");

fn hwnd(id: WindowId) -> HWND {
    HWND(id.0 as _)
}

fn token() -> HANDLE {
    // Inert data, never dereferenced or closed. A destroyed window loses its
    // property list even when Windows recycles its numeric handle.
    HANDLE(std::process::id() as usize as _)
}

/// A previous session can leave a property on a surviving client window.
/// Its value is not proof of ownership, even if Windows recycled the PID.
pub(super) fn has_markers(windows: &[WindowSnapshot]) -> bool {
    windows.iter().any(|w| {
        if !matches!(w.class.as_str(), "EVA_ChildWindow" | "EVA_Window_Dblclk") {
            return false;
        }
        // SAFETY: Probe our property name without using its value as a handle.
        !unsafe { GetPropW(hwnd(w.id), MARKER) }.0.is_null()
    })
}

fn failure(message: &str) -> Error {
    Error::new(E_FAIL, message)
}

fn hidden_or_minimized(owner: &WindowSnapshot) -> bool {
    // SAFETY: The caller has just read this owner's PID and visibility.
    !owner.visible || unsafe { IsIconic(hwnd(owner.id)) }.as_bool()
}

fn responsive(target: HWND) -> Result<()> {
    // SAFETY: WM_NULL carries no data. Abort the probe on a hung or destroyed target.
    let result = unsafe {
        SendMessageTimeoutW(
            target,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
            100,
            None,
        )
    };
    if result.0 == 0 {
        return Err(failure("창이 응답하지 않아 변경을 중단했습니다."));
    }
    Ok(())
}

/// Check all regions against the same physical client area, without rounding
/// allowances. Never change a window that lies outside the actual client.
pub(super) fn client_contains(parent: WindowId, regions: &[Rect]) -> bool {
    let target = hwnd(parent);
    let mut rect = RECT::default();
    let mut origin = POINT::default();
    // SAFETY: Both output buffers are live. Only read the client's current bounds.
    unsafe {
        if IsIconic(target).as_bool()
            || GetClientRect(target, &mut rect).is_err()
            || !ClientToScreen(target, &mut origin).as_bool()
        {
            return false;
        }
    }
    let (Some(right), Some(bottom)) = (
        origin.x.checked_add(rect.right),
        origin.y.checked_add(rect.bottom),
    ) else {
        return false;
    };
    let client = Rect {
        left: origin.x,
        top: origin.y,
        right,
        bottom,
    };
    client.is_valid() && regions.iter().all(|r| r.is_valid() && client.contains(*r))
}

#[derive(Clone, Copy)]
enum Change {
    Hidden,
    Height(i32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Restore {
    Complete,
    Paused,
}

struct Entry {
    original: WindowSnapshot,
    change: Change,
    committed: bool,
}

fn set(target: HWND, change: Change, original: &WindowSnapshot, undo: bool) -> Result<()> {
    let mut flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOMOVE;
    let r = original.rect;
    let (width, height) = match change {
        Change::Hidden => {
            flags |= SWP_NOSIZE | if undo { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
            (0, 0)
        }
        Change::Height(height) => (
            r.right - r.left,
            if undo { r.bottom - r.top } else { height },
        ),
    };
    // SAFETY: We revalidated ownership, handle, class and bounds. No pointers
    // cross processes. Do not activate, reorder, move or close any window.
    unsafe { SetWindowPos(target, None, 0, 0, width, height, flags) }
}

pub(super) struct Journal<'a> {
    process: &'a Process,
    entries: Vec<Entry>,
}

impl<'a> Journal<'a> {
    pub(super) fn new(process: &'a Process) -> Self {
        Self {
            process,
            entries: Vec::with_capacity(3),
        }
    }

    pub(super) fn hide(&mut self, w: &WindowSnapshot) -> Result<()> {
        self.apply(w, Change::Hidden)
    }

    pub(super) fn expand(&mut self, w: &WindowSnapshot, bottom: i32) -> Result<()> {
        let Some(height) = bottom.checked_sub(w.rect.top) else {
            return Err(failure("영역 계산 한도를 벗어났습니다."));
        };
        if !matches!(w.relation, Relation::Child { .. }) || bottom <= w.rect.bottom {
            return Err(failure("확장할 자식 창의 경계가 올바르지 않습니다."));
        }
        self.apply(w, Change::Height(height))
    }

    fn current(&self, w: &WindowSnapshot) -> Option<WindowSnapshot> {
        if self.process.info.key != w.process || w.id.0 == 0 {
            return None;
        }
        let now = window::read(
            hwnd(w.id),
            self.process,
            matches!(w.relation, Relation::Child { .. }),
        )?;
        (now.class == w.class && now.relation == w.relation).then_some(now)
    }

    fn apply(&mut self, w: &WindowSnapshot, change: Change) -> Result<()> {
        let target = hwnd(w.id);
        if !w.visible || !w.rect.is_valid() || self.current(w).as_ref() != Some(w) {
            return Err(failure("대상 창이 바뀌어 적용하지 않았습니다."));
        }
        responsive(target)?;
        if self.current(w).as_ref() != Some(w) || !own_visibility(target) {
            return Err(failure("대상 창이 바뀌어 적용하지 않았습니다."));
        }
        // The parent can shrink without changing the child's own snapshot.
        if let (Change::Height(height), Relation::Child { parent }) = (change, w.relation) {
            let expanded = Rect {
                bottom: w.rect.top + height, // checked_sub in expand
                ..w.rect
            };
            if !client_contains(parent, &[expanded]) {
                return Err(failure("목록을 확장할 영역이 현재 메인 창을 벗어납니다."));
            }
        }
        // SAFETY: MARKER is static. Do not replace an existing property. The
        // session owns only this process-ID value until cleanup or destruction.
        unsafe {
            if !GetPropW(target, MARKER).0.is_null() {
                return Err(failure("다른 세션이 이 창을 관리하고 있습니다."));
            }
            SetPropW(target, MARKER, Some(token()))?;
        }
        self.entries.push(Entry {
            original: w.clone(),
            change,
            committed: false,
        });
        if self.current(w).as_ref() != Some(w) || !marked(target) {
            return Err(failure("변경 직전에 대상 창이 바뀌었습니다."));
        }
        set(target, change, w, false)?;
        // The journal must clean up markers even when the last identity check
        // failed, but only a successful write authorizes an undo.
        if let Some(entry) = self.entries.last_mut() {
            entry.committed = true;
        }
        let Some(now) = self.current(w) else {
            return Err(failure("변경한 창을 다시 확인할 수 없습니다."));
        };
        if !marked(target) || !applied(&now, w, change) {
            return Err(failure("요청한 창 상태를 확인하지 못했습니다."));
        }
        Ok(())
    }

    pub(super) fn intact(&self, expands_list: bool) -> bool {
        // Both views hide the popup and slot. Only a list owns a height change.
        self.entries.len() == 2 + usize::from(expands_list)
            && self.entries.iter().enumerate().all(|(index, entry)| {
                let before = &entry.original;
                entry.committed
                    && matches!(entry.change, Change::Height(_)) == (index == 2)
                    && marked(hwnd(before.id))
                    && self.current(before).is_some_and(|now| {
                        applied(&now, before, entry.change) && now.dpi == before.dpi
                    })
            })
    }

    pub(super) fn owner_paused(&self, owner: &WindowSnapshot) -> bool {
        self.entries.iter().any(|entry| {
            entry.committed
                && entry.original.relation
                    == Relation::TopLevel {
                        owner: Some(owner.id),
                    }
        }) && self
            .current(owner)
            .as_ref()
            .is_some_and(hidden_or_minimized)
    }

    fn undo(&self, entry: &Entry, defer_for: Option<&WindowSnapshot>) -> Result<Restore> {
        if !entry.committed {
            return Ok(Restore::Complete);
        }
        let before = &entry.original;
        let target = hwnd(before.id);
        // SAFETY: IsWindow accepts potentially stale handles. Never restore a
        // recycled handle, including one reused by the same process and class.
        if !self.process.is_running() || !unsafe { IsWindow(Some(target)) }.as_bool() {
            return Ok(Restore::Complete);
        }
        if !marked(target) {
            return Err(failure("창의 변경 기록을 확인할 수 없습니다."));
        }
        if responsive(target).is_err() {
            if !marked(target) || self.current(before).is_none() {
                return Err(failure("복원 재시도 전에 창의 소속이 바뀌었습니다."));
            }
            responsive(target)?;
        }
        let Some(now) = self.current(before) else {
            return Err(failure("창의 소속이나 구조가 바뀌었습니다."));
        };
        if !marked(target) {
            return Err(failure("복원할 창의 식별 표식이 사라졌습니다."));
        }
        if matches!(entry.change, Change::Height(_)) {
            if now.dpi == 0 || now.dpi != before.dpi || !now.rect.is_valid() {
                return Err(failure(
                    "DPI가 달라졌거나 창 크기를 확인할 수 없어 복원하지 않았습니다.",
                ));
            }
            // This window still has our identity marker, but its owner has
            // replaced the size we wrote. We no longer own its dimensions.
            if !applied(&now, before, entry.change) {
                return Ok(Restore::Complete);
            }
        } else {
            if original_state(&now, before, entry.change) {
                return Ok(Restore::Complete);
            }
            if !applied(&now, before, entry.change) {
                return Err(failure("복원하기 전에 창의 표시 상태가 달라졌습니다."));
            }
        }
        if let Relation::TopLevel { owner: Some(owner) } = before.relation {
            // Recheck after responsive(): minimization can race an ongoing
            // restore. Never show an owned popup by itself, even on shutdown.
            let main = window::read(hwnd(owner), self.process, false)
                .ok_or_else(|| failure("팝업의 소유 창을 확인할 수 없습니다."))?;
            if !marked(target)
                || defer_for.is_some_and(|expected| {
                    main.id != expected.id
                        || main.process != expected.process
                        || main.class != expected.class
                        || main.relation != expected.relation
                })
            {
                return Err(failure("팝업이나 소유 창이 변경되어 복원을 중단했습니다."));
            }
            if hidden_or_minimized(&main) {
                if defer_for.is_some() {
                    return Ok(Restore::Paused);
                }
                return Err(failure(
                    "소유 창이 보이지 않아 팝업을 다시 표시하지 않았습니다.",
                ));
            }
            // A hidden owned popup need not follow its owner. Never reveal
            // stale bounds outside the owner or on top of unrelated content.
            if !aligned_bottom(&main, &now) || !client_contains(main.id, &[now.rect]) {
                return Err(failure(
                    "팝업이 메인 창 하단과 맞지 않아 다시 표시하지 않았습니다.",
                ));
            }
        }
        set(target, entry.change, before, true)?;
        if !self
            .current(before)
            .is_some_and(|now| original_state(&now, before, entry.change))
        {
            return Err(failure("복원한 창 상태를 확인하지 못했습니다."));
        }
        Ok(Restore::Complete)
    }

    pub(super) fn restore(&mut self) -> Result<()> {
        // A final restore cannot wait for an invisible owner to return.
        self.restore_entries(None).map(|_| ())
    }

    pub(super) fn restore_visible(&mut self, owner: &WindowSnapshot) -> Result<Restore> {
        if self.owner_paused(owner) {
            return Ok(Restore::Paused);
        }
        self.restore_entries(Some(owner))
    }

    fn restore_entries(&mut self, defer_for: Option<&WindowSnapshot>) -> Result<Restore> {
        let mut result = Ok(Restore::Complete);
        while let Some(entry) = self.entries.pop() {
            let target = hwnd(entry.original.id);
            // Always attempt the remaining entries when one restoration fails.
            let deferred_owner = defer_for.filter(|_| result.is_ok());
            match self.undo(&entry, deferred_owner) {
                Ok(Restore::Paused) => {
                    self.entries.push(entry);
                    return Ok(Restore::Paused);
                }
                outcome => result = result.and(outcome),
            }
            if marked(target) {
                // SAFETY: Remove only our own temporary token, never user data.
                let removed = unsafe { RemovePropW(target, MARKER) };
                result = result.and(removed.map(|_| Restore::Complete));
            }
        }
        result
    }
}

fn marked(target: HWND) -> bool {
    // SAFETY: Read only our named property. No pointer is dereferenced.
    unsafe { GetPropW(target, MARKER) == token() }
}

fn applied(now: &WindowSnapshot, before: &WindowSnapshot, change: Change) -> bool {
    match change {
        Change::Hidden => !own_visibility(hwnd(now.id)),
        Change::Height(h) => {
            now.rect.is_valid()
                && now.rect.right - now.rect.left == before.rect.right - before.rect.left
                && now.rect.bottom - now.rect.top == h
        }
    }
}

fn original_state(now: &WindowSnapshot, before: &WindowSnapshot, change: Change) -> bool {
    match change {
        Change::Hidden => own_visibility(hwnd(now.id)),
        Change::Height(_) => {
            now.dpi == before.dpi
                && now.rect.is_valid()
                && now.rect.right - now.rect.left == before.rect.right - before.rect.left
                && now.rect.bottom - now.rect.top == before.rect.bottom - before.rect.top
        }
    }
}

impl Drop for Journal<'_> {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}
