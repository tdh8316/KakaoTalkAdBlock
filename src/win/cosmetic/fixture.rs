//! Desktop-only tests of the complete EVA layout.
//! End-to-end timing on the test thread's own off-screen EVA-shaped windows.
//! No discovery, image verification override or foreign HWND enters the runtime.

use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SWP_HIDEWINDOW,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos,
            UnregisterClassW, WINDOW_STYLE, WNDCLASSW, WS_CHILD, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
        },
    },
    core::{Error, PCWSTR, Result, w},
};

use super::{
    Journal, Process, Scheduler, capture, check, events::Registration, stable_after_apply, window,
};
use crate::cosmetic::discovery::WindowId;

type Class = (PCWSTR, WINDOW_STYLE);
const MAIN: Class = (w!("EVA_Window_Dblclk"), WS_POPUP);
const CHILD: Class = (w!("EVA_ChildWindow"), WS_CHILD);
const VIEW: Class = (w!("EVA_Window"), WS_CHILD);
const LIST: Class = (w!("EVA_VH_ListControl_Dblclk"), WS_CHILD);
const BROWSER: Class = (w!("Chrome_WidgetWin_0"), WS_CHILD);
const ORIGIN: i32 = -20_000;
const WIDTH: i32 = 360;
const HEIGHT: i32 = 600;
const BAND: i32 = 80;

unsafe extern "system" fn default_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: Pass the system message through unchanged to the default procedure.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

struct Tree {
    instance: HINSTANCE,
    classes: Vec<PCWSTR>,
    handles: Vec<HWND>,
}

impl Tree {
    fn new() -> Result<Self> {
        // SAFETY: Borrow only the current executable's module handle.
        let instance = HINSTANCE(unsafe { GetModuleHandleW(None)? }.0);
        let mut tree = Self {
            instance,
            classes: Vec::new(),
            handles: Vec::new(),
        };
        for (name, _) in [MAIN, CHILD, VIEW, LIST, BROWSER] {
            let class = WNDCLASSW {
                lpfnWndProc: Some(default_proc),
                hInstance: instance,
                lpszClassName: name,
                ..Default::default()
            };
            // SAFETY: Process-local classes use immutable names and the system window procedure.
            if unsafe { RegisterClassW(&class) } == 0 {
                return Err(Error::from_thread());
            }
            tree.classes.push(name);
        }
        Ok(tree)
    }

    fn create(
        &mut self,
        (class, style): Class,
        title: PCWSTR,
        parent: Option<HWND>,
        y: i32,
        height: i32,
    ) -> Result<HWND> {
        let (extended, origin) = if style == WS_POPUP {
            (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, ORIGIN)
        } else {
            (Default::default(), 0)
        };
        // SAFETY: Our own classes, literal strings and optional parent/owner from this tree only.
        let hwnd = unsafe {
            CreateWindowExW(
                extended,
                class,
                title,
                style | WS_VISIBLE,
                origin,
                origin + y,
                WIDTH,
                height,
                parent,
                None,
                Some(self.instance),
                None,
            )?
        };
        self.handles.push(hwnd);
        Ok(hwnd)
    }

    fn build(&mut self, height: i32, popup_height: i32) -> Result<HWND> {
        let slot_top = height - BAND;
        let main = self.create(MAIN, w!("fixture"), None, 0, height)?;
        let content = self.create(CHILD, w!("OnlineMainView"), Some(main), 0, slot_top)?;
        let view = self.create(VIEW, w!("fixture"), Some(content), 0, slot_top)?;
        self.create(LIST, w!(""), Some(view), 0, slot_top)?;
        self.create(CHILD, w!(""), Some(main), slot_top, BAND)?;
        let popup = self.create(MAIN, w!(""), Some(main), slot_top, popup_height)?;
        let mut parent = popup;
        for class in [CHILD, CHILD, CHILD, BROWSER] {
            parent = self.create(class, w!(""), Some(parent), 0, popup_height)?;
        }
        Ok(popup)
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        // SAFETY: Destroy child windows first on their creating thread, even on early return.
        unsafe {
            for hwnd in self.handles.drain(..).rev() {
                let _ = DestroyWindow(hwnd);
            }
            for name in self.classes.drain(..) {
                let _ = UnregisterClassW(name, Some(self.instance));
            }
        }
    }
}

fn show(popup: HWND, visible: bool) -> Result<()> {
    let visibility = if visible {
        SWP_SHOWWINDOW
    } else {
        SWP_HIDEWINDOW
    };
    // SAFETY: Only change visibility of the test popup. Never activate it.
    unsafe {
        SetWindowPos(
            popup,
            None,
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOMOVE | SWP_NOSIZE | visibility,
        )
    }
}

fn trial(
    process: &Process,
    tree: &Tree,
    popup: HWND,
    miss_event: bool,
) -> Result<(Duration, Duration)> {
    show(popup, false)?;
    let mut scheduler = Scheduler::new(Instant::now());
    scheduler.scanned(Instant::now());
    assert_eq!(
        check(process.info, &capture(process)?),
        Err(super::Status::Watching)
    );
    // In the event case let the previous scan's minimum interval expire.
    // In the missed-event case show immediately after a scan to exercise a full poll.
    if !miss_event {
        std::thread::sleep(Duration::from_millis(120));
    }
    let mut hook = Registration::attach(process.info.key.pid)?;
    let start = Instant::now();
    show(popup, true)?;
    let mut notified = false;
    let mut previous = None;
    let banner = loop {
        let now = Instant::now();
        let wait = scheduler.remaining(now);
        if !wait.is_zero() {
            if hook.wait(wait)? {
                notified = true;
                if !miss_event {
                    scheduler.notify(Instant::now());
                }
            }
            continue;
        }
        assert!(notified, "no real WinEvent was received for the test popup");
        scheduler.scanned(now);
        let current = check(process.info, &capture(process)?).expect("visible fixture banner");
        if let Some(first) = previous {
            assert_eq!(first, current);
            break current;
        }
        previous = Some(current);
        scheduler.notify(now);
    };
    for snapshot in [&banner.main, &banner.popup, &banner.slot, &banner.content] {
        assert!(
            tree.handles
                .iter()
                .any(|h| WindowId(h.0 as usize) == snapshot.id)
        );
    }
    let mut journal = Journal::new(process);
    journal.hide(&banner.popup)?;
    journal.hide(&banner.slot)?;
    journal.expand(&banner.content, banner.slot.rect.bottom)?;
    assert!(journal.intact() && stable_after_apply(process.info, &banner, capture(process)?));
    let applied = start.elapsed();
    let undo = Instant::now();
    journal.restore()?;
    assert_eq!(check(process.info, &capture(process)?), Ok(banner));
    let restored = undo.elapsed();
    hook.detach()?;
    Ok((applied, restored))
}

fn report(label: &str, mut times: Vec<Duration>) {
    times.sort_unstable();
    let n = times.len();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    eprintln!(
        "{label} n={n} median_ms={:.2} p95_ms={:.2} max_ms={:.2}",
        (ms(times[(n - 1) / 2]) + ms(times[n / 2])) / 2.0,
        ms(times[(95 * n).div_ceil(100) - 1]),
        ms(times[n - 1]),
    );
}

fn fixture_process() -> Process {
    let mut process = Process::for_test();
    assert_eq!(process.info.key.pid, std::process::id());
    process.info.version = Some([1, 2, 3, 4]);
    process.info.standard_path = true;
    process
}

#[test]
#[ignore = "requires a Windows desktop, run serially"]
fn compact_list_expands_to_the_slot_even_when_the_popup_is_shorter() -> Result<()> {
    let _dpi = window::ThreadDpi::physical_pixels()?;
    let process = fixture_process();
    let mut tree = Tree::new()?;
    // Both the popup and the slot exceed a quarter of this owner's height.
    let popup = tree.build(280, BAND - 1)?;
    let banner = check(process.info, &capture(&process)?).expect("compact fixture banner");
    assert_eq!(banner.popup.id, WindowId(popup.0 as usize));
    assert_eq!(banner.popup.rect.bottom + 1, banner.slot.rect.bottom);

    let mut journal = Journal::new(&process);
    journal.hide(&banner.popup)?;
    journal.hide(&banner.slot)?;
    journal.expand(&banner.content, banner.slot.rect.bottom)?;
    let applied = capture(&process)?;
    let content = applied
        .windows
        .iter()
        .find(|w| w.id == banner.content.id)
        .unwrap();
    assert_eq!(content.rect.bottom, banner.slot.rect.bottom);
    assert!(journal.intact() && stable_after_apply(process.info, &banner, applied));
    journal.restore()?;
    assert_eq!(check(process.info, &capture(&process)?), Ok(banner));
    Ok(())
}

#[test]
#[ignore = "requires a Windows desktop, run serially with --nocapture"]
fn measure_event_and_poll_through_verified_restore() -> Result<()> {
    let _dpi = window::ThreadDpi::physical_pixels()?;
    let process = fixture_process();
    let mut tree = Tree::new()?;
    let popup = tree.build(HEIGHT, BAND)?;
    let mut partial = capture(&process)?;
    partial.skipped_windows = 1;
    assert_eq!(
        check(process.info, &partial),
        Err(super::Status::Unconfirmed)
    );
    partial.skipped_windows = 0;
    partial
        .windows
        .retain(|w| w.class != "EVA_VH_ListControl_Dblclk");
    assert_eq!(
        check(process.info, &partial),
        Err(super::Status::Unconfirmed)
    );
    trial(&process, &tree, popup, false)?; // warmup
    let mut events = Vec::new();
    let mut polls = Vec::new();
    let mut restores = Vec::new();
    for (count, miss, samples) in [(20, false, &mut events), (2, true, &mut polls)] {
        for _ in 0..count {
            let (apply, restore) = trial(&process, &tree, popup, miss)?;
            samples.push(apply);
            restores.push(restore);
        }
    }
    report("fixture.show_to_applied.event", events);
    report("fixture.show_to_applied.poll", polls);
    report("fixture.restore", restores);
    Ok(())
}
