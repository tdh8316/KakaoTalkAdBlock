use windows::{
    Win32::{
        Foundation::{E_OUTOFMEMORY, HWND, LPARAM, RECT},
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
                SetThreadDpiAwarenessContext,
            },
            WindowsAndMessaging::{
                EnumChildWindows, EnumWindows, GA_PARENT, GW_OWNER, GWL_STYLE, GetAncestor,
                GetClassNameW, GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextW,
                GetWindowThreadProcessId, IsWindow, IsWindowVisible, WS_VISIBLE,
            },
        },
    },
    core::{BOOL, Error, Result},
};

use super::process::Process;
use crate::cosmetic::{
    discovery::{Observation, Relation, WindowId, WindowSnapshot},
    geometry::Rect,
    profiles::{Class, TitleHint},
};

#[cfg(test)]
mod fixture;

pub(super) struct ThreadDpi(DPI_AWARENESS_CONTEXT);

impl ThreadDpi {
    pub(super) fn physical_pixels() -> Result<Self> {
        // SAFETY: A documented context for this thread only, restored on Drop.
        let old =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if old.0.is_null() {
            return Err(Error::from_thread());
        }
        Ok(Self(old))
    }
}

impl Drop for ThreadDpi {
    fn drop(&mut self) {
        // SAFETY: This private guard stays on the same thread, holding its previous context.
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

#[derive(Default)]
struct Handles {
    items: Vec<HWND>,
    failed: bool,
}

// Keep Rust allocation failures and unwinding out of the Windows ABI.
unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: enumerate passes a live exclusive pointer for synchronous callbacks.
    let data = unsafe { &mut *(lparam.0 as *mut Handles) };
    if data.items.try_reserve(1).is_err() {
        data.failed = true;
        return BOOL(0);
    }
    data.items.push(hwnd);
    BOOL(1)
}

fn enumerate(parent: Option<HWND>) -> Result<Vec<HWND>> {
    let mut data = Handles::default();
    let param = LPARAM((&raw mut data) as isize);
    // SAFETY: Both APIs complete all callbacks before returning. The callback
    // only appends handles, and the parent, if any, came from EnumWindows.
    let result = unsafe {
        if parent.is_some() {
            // EnumChildWindows visits all descendants and its return value is unused.
            let _ = EnumChildWindows(parent, Some(collect), param);
            Ok(())
        } else {
            EnumWindows(Some(collect), param)
        }
    };
    if data.failed {
        return Err(Error::from_hresult(E_OUTOFMEMORY));
    }
    result?;
    Ok(data.items)
}

fn id(hwnd: HWND) -> WindowId {
    WindowId(hwnd.0 as usize)
}

fn pid(hwnd: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: pid is a valid writable output. A vanished handle leaves it at zero.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

fn title_hint(hwnd: HWND, class: Class) -> TitleHint {
    if class == Class::Other {
        return TitleHint::Unknown;
    }
    // Read just enough UTF-16 units for the fixed hints and a truncation check.
    let mut buffer = [0u16; 32];
    // SAFETY: The initialized stack slice is writable for the entire call.
    let len = unsafe { GetWindowTextW(hwnd, &mut buffer) } as usize;
    if len >= buffer.len() - 1 {
        return TitleHint::Unknown;
    }
    TitleHint::from_utf16(&buffer[..len])
}

fn class_name(hwnd: HWND) -> Option<String> {
    let mut buffer = [0u16; 257];
    // SAFETY: GetClassNameW receives the exact writable slice length.
    let len = unsafe { GetClassNameW(hwnd, &mut buffer) } as usize;
    if len == 0 || len >= buffer.len() - 1 {
        return None;
    }
    String::from_utf16(&buffer[..len]).ok()
}

pub(super) fn own_visibility(target: HWND) -> bool {
    // SAFETY: Read only the visibility bit. No returned value is dereferenced.
    unsafe { GetWindowLongW(target, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0 }
}

pub(super) fn read(hwnd: HWND, process: &Process, child: bool) -> Option<WindowSnapshot> {
    let key = process.info.key;
    if !process.is_running() || pid(hwnd) != key.pid {
        return None;
    }
    let class = class_name(hwnd)?;
    let mut bounds = RECT::default();
    // SAFETY: All queries use borrowed window handles and a live rectangle.
    // No returned handle is owned. Recheck the process and HWND after sampling.
    let (relation, visible, dpi) = unsafe {
        let relation = if child {
            let parent = GetAncestor(hwnd, GA_PARENT);
            if parent.0.is_null() {
                return None;
            }
            Relation::Child { parent: id(parent) }
        } else {
            Relation::TopLevel {
                owner: GetWindow(hwnd, GW_OWNER).ok().map(id),
            }
        };
        GetWindowRect(hwnd, &mut bounds).ok()?;
        (
            relation,
            IsWindowVisible(hwnd).as_bool(),
            GetDpiForWindow(hwnd),
        )
    };
    let style_visible = visible || own_visibility(hwnd);
    let title = title_hint(hwnd, Class::identify(&class));
    // SAFETY: Check a potentially stale handle without dereferencing it.
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool()
        || pid(hwnd) != key.pid
        || !process.is_running()
        || class_name(hwnd)? != class
    {
        return None;
    }
    Some(WindowSnapshot {
        id: id(hwnd),
        process: key,
        relation,
        class,
        title,
        rect: Rect {
            left: bounds.left,
            top: bounds.top,
            right: bounds.right,
            bottom: bounds.bottom,
        },
        dpi,
        visible,
        style_visible,
    })
}

pub(super) fn scan(processes: &[Process], report: &mut Observation) -> Result<()> {
    let _dpi = ThreadDpi::physical_pixels()?;
    let lookup = |hwnd| {
        let pid = pid(hwnd);
        processes.iter().find(|p| p.info.key.pid == pid)
    };
    for top in enumerate(None)? {
        let Some(process) = lookup(top) else { continue };
        let Some(root) = read(top, process, false) else {
            report.skipped_windows += 1;
            continue;
        };
        report.windows.push(root);
        for child in enumerate(Some(top))? {
            let Some(process) = lookup(child) else {
                continue;
            };
            if let Some(item) = read(child, process, true) {
                report.windows.push(item);
            } else {
                report.skipped_windows += 1;
            }
        }
    }
    Ok(())
}
