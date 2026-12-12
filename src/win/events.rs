//! Deliver WinEvent hints to the GUI worker without borrowing any worker state.
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, HWND, WAIT_FAILED},
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
            WindowsAndMessaging::{
                DispatchMessageW, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
                EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_PARENTCHANGE,
                EVENT_OBJECT_SHOW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
                OBJID_WINDOW, PM_REMOVE, PeekMessageW, QS_ALLINPUT, TranslateMessage,
                WINEVENT_OUTOFCONTEXT, WM_QUIT,
            },
        },
    },
    core::{Error, Result},
};

// The filter lease ensures that only one worker consumes this flag.
static DIRTY: AtomicBool = AtomicBool::new(false);

fn relevant(event: u32, object: i32, child: i32) -> bool {
    object == OBJID_WINDOW.0
        && child == 0
        && matches!(
            event,
            EVENT_OBJECT_CREATE
                | EVENT_OBJECT_DESTROY
                | EVENT_OBJECT_SHOW
                | EVENT_OBJECT_HIDE
                | EVENT_OBJECT_LOCATIONCHANGE
                | EVENT_OBJECT_NAMECHANGE
                | EVENT_OBJECT_PARENTCHANGE
        )
}

unsafe extern "system" fn on_event(
    _: HWINEVENTHOOK,
    event: u32,
    _: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    // Comparisons and atomic stores cannot panic, even on callback reentry.
    if relevant(event, object, child) {
        DIRTY.store(true, Ordering::Release);
    }
}

pub(super) struct Registration {
    hook: Option<HWINEVENTHOOK>,
    _filter: super::instance::Lease,
}

impl Registration {
    pub(super) fn attach(pid: u32) -> Result<Self> {
        // A zero PID would subscribe to every process on this desktop.
        if pid == 0 {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let filter = super::instance::filter()?;
        DIRTY.store(false, Ordering::Release);
        // SAFETY: Out-of-context delivery on this thread requires no DLL.
        // The callback lives for the process lifetime and the PID is nonzero.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_CREATE,
                EVENT_OBJECT_PARENTCHANGE,
                None,
                Some(on_event),
                pid,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if hook.is_invalid() {
            return Err(Error::new(E_FAIL, "창 이벤트를 등록하지 못했습니다."));
        }
        Ok(Self {
            hook: Some(hook),
            _filter: filter,
        })
    }

    /// Pump on the GUI worker that installed this hook. The main UI has its
    /// own queue, and never needs to wait for a process scan or a WinEvent.
    pub(super) fn wait(&self, timeout: Duration) -> Result<bool> {
        // Limit the delay before checking the latest enable/disable request.
        let millis = timeout.as_millis().clamp(1, 50) as u32;
        dispatch(millis)?;
        Ok(DIRTY.swap(false, Ordering::AcqRel))
    }

    pub(super) fn detach(&mut self) -> Result<()> {
        if let Some(hook) = self.hook.take() {
            // SAFETY: The guard stays on the installing thread. take() prevents
            // a second attempt to release the same registration.
            if !unsafe { UnhookWinEvent(hook) }.as_bool() {
                return Err(Error::new(E_FAIL, "창 이벤트 등록을 해제하지 못했습니다."));
            }
        }
        Ok(())
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let _ = self.detach();
    }
}

fn dispatch(timeout_ms: u32) -> Result<()> {
    let mut message = MSG::default();
    // SAFETY: Wait on this thread's queue without borrowing any handles.
    if unsafe { MsgWaitForMultipleObjectsEx(None, timeout_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE) }
        == WAIT_FAILED
    {
        return Err(Error::from_thread());
    }
    // A bounded batch keeps the stop check reachable during event storms.
    for _ in 0..32 {
        // SAFETY: The message outlives all calls; PeekMessageW also delivers
        // pending out-of-context events when there is no posted message.
        if !unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            break;
        }
        if message.message == WM_QUIT {
            return Err(Error::new(E_FAIL, "창 이벤트 처리가 종료되었습니다."));
        }
        // SAFETY: This is an unmodified message from our own thread's queue.
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use windows::{
        Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, EVENT_OBJECT_FOCUS, OBJID_CLIENT, WS_POPUP,
        },
        core::w,
    };

    #[test]
    fn accepts_only_window_lifecycle_layout_and_name_changes() {
        assert!(relevant(EVENT_OBJECT_SHOW, OBJID_WINDOW.0, 0));
        assert!(relevant(EVENT_OBJECT_LOCATIONCHANGE, OBJID_WINDOW.0, 0));
        assert!(!relevant(EVENT_OBJECT_FOCUS, OBJID_WINDOW.0, 0));
        assert!(!relevant(EVENT_OBJECT_NAMECHANGE, OBJID_CLIENT.0, 0));
        assert!(!relevant(EVENT_OBJECT_CREATE, OBJID_WINDOW.0, 1));
    }

    #[test]
    fn refuses_a_global_hook() {
        assert!(matches!(Registration::attach(0), Err(e) if e.code() == E_INVALIDARG));
    }

    #[test]
    #[ignore = "requires a Windows desktop"]
    fn local_window_events_wake_the_worker_after_each_registration() -> Result<()> {
        let pid = std::process::id();
        for _ in 0..2 {
            let mut hook = Registration::attach(pid)?;
            assert!(Registration::attach(pid).is_err());
            // SAFETY: Create a hidden STATIC fixture and destroy it on the
            // same thread. No foreign window handles are used.
            unsafe {
                let hwnd = CreateWindowExW(
                    Default::default(),
                    w!("STATIC"),
                    w!(""),
                    WS_POPUP,
                    0,
                    0,
                    50,
                    50,
                    None,
                    None,
                    None,
                    None,
                )?;
                DestroyWindow(hwnd)?;
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            while !hook.wait(Duration::from_millis(50))? {
                assert!(Instant::now() < deadline, "no local window event");
            }
            hook.detach()?;
        }
        Ok(())
    }
}
