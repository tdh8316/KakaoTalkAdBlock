//! Only the test thread's own off-screen windows are mutated here.

use windows::{
    Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SWP_HIDEWINDOW,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos,
            ShowWindow, WS_CHILD, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
        },
    },
    core::{Result, w},
};

use super::{Journal, Restore};
use crate::{
    cosmetic::discovery::{Relation, WindowSnapshot},
    win::{
        process::Process,
        window::{ThreadDpi, read},
    },
};

const ORIGIN: i32 = -20_000;
const WIDTH: i32 = 360;
const HEIGHT: i32 = 600;
const HEADER: i32 = 40;
const BAND: i32 = 80;

struct Window(HWND);

impl Window {
    fn new(parent: Option<&Self>, child: bool, top: i32, height: i32) -> Result<Self> {
        let (ex_style, style, origin) = if child {
            (Default::default(), WS_CHILD, 0)
        } else {
            (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, WS_POPUP, ORIGIN)
        };
        // SAFETY: These built-in STATIC windows and their parent/owner all
        // belong to this thread. Neither popup can take activation.
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                w!("STATIC"),
                w!(""),
                style | WS_VISIBLE,
                origin,
                origin + top,
                WIDTH,
                height,
                parent.map(|window| window.0),
                None,
                None,
                None,
            )?
        };
        Ok(Self(hwnd))
    }

    fn place(&self, x: i32, y: i32, height: i32) -> Result<()> {
        // SAFETY: Move only this thread's off-screen fixture without activation.
        unsafe {
            SetWindowPos(
                self.0,
                None,
                x,
                y,
                WIDTH,
                height,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: Each window is destroyed once by its creating thread.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

struct Fixture {
    // Field order ensures the popup and children are destroyed before the root.
    popup: Window,
    slot: Window,
    content: Window,
    root: Window,
}

impl Fixture {
    fn new() -> Result<Self> {
        let root = Window::new(None, false, 0, HEIGHT)?;
        let content = Window::new(Some(&root), true, HEADER, HEIGHT - HEADER - BAND)?;
        let slot = Window::new(Some(&root), true, HEIGHT - BAND, BAND)?;
        let popup = Window::new(Some(&root), false, HEIGHT - BAND, BAND)?;
        Ok(Self {
            popup,
            slot,
            content,
            root,
        })
    }

    fn snapshot(&self, process: &Process) -> [WindowSnapshot; 4] {
        [
            read(self.root.0, process, false).unwrap(),
            read(self.popup.0, process, false).unwrap(),
            read(self.slot.0, process, true).unwrap(),
            read(self.content.0, process, true).unwrap(),
        ]
    }

    fn show_owner(&self, visible: bool) -> Result<()> {
        let visibility = if visible {
            SWP_SHOWWINDOW
        } else {
            SWP_HIDEWINDOW
        };
        // SAFETY: Change only visibility on this test thread's off-screen owner.
        unsafe {
            SetWindowPos(
                self.root.0,
                None,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | visibility,
            )
        }
    }
}

#[test]
#[ignore = "requires a Windows desktop"]
fn stale_marker_prevents_a_new_session_from_adopting_a_window() -> Result<()> {
    let _dpi = ThreadDpi::physical_pixels()?;
    let process = Process::for_test();
    let fixture = Fixture::new()?;
    let original = fixture.snapshot(&process);
    let mut evidence = original[1].clone();
    evidence.class = "EVA_Window_Dblclk".into();
    let scan = std::slice::from_ref(&evidence);
    assert!(!super::has_markers(scan));
    // SAFETY: Our test popup owns this inert property. Leave a token equal
    // to the current PID to model an ID recycled after a forced exit.
    unsafe { super::SetPropW(fixture.popup.0, super::MARKER, Some(super::token()))? };
    assert!(super::has_markers(scan));
    let mut journal = Journal::new(&process);
    assert!(journal.hide(&original[1]).is_err());
    journal.restore()?;
    assert!(super::has_markers(scan));
    assert_eq!(original, fixture.snapshot(&process));
    // SAFETY: Only the fixture that set this property removes it.
    unsafe { super::RemovePropW(fixture.popup.0, super::MARKER)? };
    assert!(!super::has_markers(scan));
    Ok(())
}

#[test]
#[ignore = "requires a Windows desktop"]
fn restores_popup_slot_and_content_on_request_and_on_drop() -> Result<()> {
    let _dpi = ThreadDpi::physical_pixels()?;
    let process = Process::for_test();
    let fixture = Fixture::new()?;
    let original = fixture.snapshot(&process);
    let [root, popup, slot, content] = &original;
    assert!(original.iter().all(|w| w.visible));
    assert_eq!(popup.rect, slot.rect);
    assert_eq!(slot.rect.top, content.rect.bottom);
    assert_eq!(slot.relation, Relation::Child { parent: root.id });
    assert_eq!(
        popup.relation,
        Relation::TopLevel {
            owner: Some(root.id)
        }
    );

    for explicit_restore in [true, false] {
        let mut journal = Journal::new(&process);
        journal.hide(popup)?;
        journal.hide(slot)?;
        journal.expand(content, slot.rect.bottom)?;
        let mut expected = original.clone();
        expected[1].visible = false;
        expected[2].visible = false;
        expected[1].style_visible = false;
        expected[2].style_visible = false;
        expected[3].rect.bottom = slot.rect.bottom;
        assert_eq!(fixture.snapshot(&process), expected);
        if explicit_restore {
            journal.restore()?;
            assert_eq!(fixture.snapshot(&process), original);
            journal.restore()?;
            assert_eq!(fixture.snapshot(&process), original);
        }
        drop(journal);
        assert_eq!(fixture.snapshot(&process), original);
    }
    Ok(())
}

#[test]
#[ignore = "requires a Windows desktop"]
fn restore_preserves_a_subsequent_layout_change() -> Result<()> {
    let _dpi = ThreadDpi::physical_pixels()?;
    let process = Process::for_test();
    let fixture = Fixture::new()?;
    let [root, popup, slot, content] = fixture.snapshot(&process);
    let mut journal = Journal::new(&process);
    journal.hide(&popup)?;
    journal.hide(&slot)?;
    journal.expand(&content, slot.rect.bottom)?;
    // SAFETY: Simulate the owner's layout pass on our own test child only.
    unsafe {
        SetWindowPos(
            fixture.content.0,
            None,
            0,
            0,
            WIDTH,
            HEIGHT - HEADER - BAND - 30,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER,
        )?;
    }
    let updated = read(fixture.content.0, &process, true).unwrap();
    assert_ne!(updated.rect, content.rect);
    assert_ne!(updated.rect.bottom, slot.rect.bottom);
    assert_eq!(journal.restore_visible(&root)?, Restore::Complete);
    assert_eq!(fixture.snapshot(&process)[3], updated);
    // Another application uses the updated dimensions as its new baseline.
    journal.hide(&popup)?;
    journal.hide(&slot)?;
    journal.expand(&updated, slot.rect.bottom)?;
    journal.restore()?;
    drop(journal);
    assert_eq!(fixture.snapshot(&process), [root, popup, slot, updated]);
    Ok(())
}

#[test]
#[ignore = "requires a Windows desktop"]
fn moving_the_owner_and_popup_preserves_their_new_positions_on_restore() -> Result<()> {
    let _dpi = ThreadDpi::physical_pixels()?;
    let process = Process::for_test();
    let fixture = Fixture::new()?;
    let mut expected = fixture.snapshot(&process);
    let [root, popup, slot, content] = &expected;
    let mut journal = Journal::new(&process);
    journal.hide(popup)?;
    journal.hide(slot)?;
    journal.expand(content, slot.rect.bottom)?;
    const DX: i32 = -420;
    const DY: i32 = 110;
    fixture.root.place(ORIGIN + DX, ORIGIN + DY, HEIGHT)?;
    fixture
        .popup
        .place(ORIGIN + DX, ORIGIN + DY + HEIGHT - BAND, BAND)?;
    assert_eq!(journal.restore_visible(root)?, Restore::Complete);
    for w in &mut expected {
        w.rect.left += DX;
        w.rect.right += DX;
        w.rect.top += DY;
        w.rect.bottom += DY;
    }
    assert_eq!(fixture.snapshot(&process), expected);
    Ok(())
}

#[test]
#[ignore = "requires a Windows desktop"]
fn restores_a_popup_with_a_one_pixel_bottom_border() -> Result<()> {
    let _dpi = ThreadDpi::physical_pixels()?;
    let process = Process::for_test();
    let fixture = Fixture::new()?;
    fixture.root.place(ORIGIN, ORIGIN, HEIGHT + 1)?;
    let before = fixture.snapshot(&process);
    let [root, popup, slot, content] = &before;
    let mut journal = Journal::new(&process);
    journal.hide(popup)?;
    journal.hide(slot)?;
    journal.expand(content, slot.rect.bottom)?;
    assert!(journal.intact(true));
    assert_eq!(journal.restore_visible(root)?, Restore::Complete);
    assert_eq!(fixture.snapshot(&process), before);
    Ok(())
}

#[test]
#[ignore = "requires a Windows desktop"]
fn an_owner_move_or_resize_must_not_expose_a_detached_popup() -> Result<()> {
    let _dpi = ThreadDpi::physical_pixels()?;
    let process = Process::for_test();
    for (x, height) in [
        (ORIGIN - WIDTH * 2, HEIGHT),
        (ORIGIN, HEIGHT + 5), // Beyond one DIP even at the 400% scaling cap.
        (ORIGIN, HEIGHT - BAND),
        (ORIGIN, HEIGHT + BAND),
    ] {
        let fixture = Fixture::new()?;
        let [root, popup, slot, content] = fixture.snapshot(&process);
        let mut journal = Journal::new(&process);
        journal.hide(&popup)?;
        journal.hide(&slot)?;
        journal.expand(&content, slot.rect.bottom)?;
        fixture.root.place(x, ORIGIN, height)?;
        assert!(journal.restore_visible(&root).is_err());
        assert!(!super::own_visibility(fixture.popup.0));
        assert!(!super::marked(fixture.popup.0));
        assert!(super::own_visibility(fixture.slot.0));
        let current = read(fixture.content.0, &process, true).unwrap();
        assert_eq!(current.rect.bottom, content.rect.bottom);
    }
    Ok(())
}

#[test]
#[ignore = "requires a Windows desktop"]
fn a_parent_resize_invalidates_a_pending_expansion() -> Result<()> {
    let _dpi = ThreadDpi::physical_pixels()?;
    let process = Process::for_test();
    let fixture = Fixture::new()?;
    let [_, _, slot, content] = fixture.snapshot(&process);
    let mut journal = Journal::new(&process);
    fixture.root.place(ORIGIN, ORIGIN, HEIGHT - BAND)?;
    assert_eq!(read(fixture.content.0, &process, true).unwrap(), content);
    assert!(journal.expand(&content, slot.rect.bottom).is_err());
    assert!(!super::marked(fixture.content.0));
    assert_eq!(read(fixture.content.0, &process, true).unwrap(), content);
    Ok(())
}

#[test]
#[ignore = "requires a Windows desktop"]
fn a_destroyed_child_does_not_prevent_restoration_of_the_remaining_windows() -> Result<()> {
    let _dpi = ThreadDpi::physical_pixels()?;
    let process = Process::for_test();
    let fixture = Fixture::new()?;
    let [root, popup, slot, content] = fixture.snapshot(&process);
    let mut journal = Journal::new(&process);
    journal.hide(&popup)?;
    journal.hide(&slot)?;
    journal.expand(&content, slot.rect.bottom)?;
    drop(fixture.content);
    assert!(!journal.intact(true));
    assert_eq!(journal.restore_visible(&root)?, Restore::Complete);
    assert_eq!(read(fixture.slot.0, &process, true), Some(slot));
    assert_eq!(read(fixture.popup.0, &process, false), Some(popup));
    assert!(!super::marked(fixture.slot.0));
    assert!(!super::marked(fixture.popup.0));
    Ok(())
}

#[test]
#[ignore = "requires a Windows desktop"]
fn hidden_or_minimized_owner_defers_restore_until_visible() -> Result<()> {
    let _dpi = ThreadDpi::physical_pixels()?;
    let process = Process::for_test();
    for minimize in [false, true] {
        let fixture = Fixture::new()?;
        let [root, popup, slot, content] = fixture.snapshot(&process);
        let mut journal = Journal::new(&process);
        journal.hide(&popup)?;
        journal.hide(&slot)?;
        journal.expand(&content, slot.rect.bottom)?;
        if minimize {
            // SAFETY: Minimize the fixture's own tool window without activation.
            let _ = unsafe { ShowWindow(fixture.root.0, SW_SHOWMINNOACTIVE) };
        } else {
            fixture.show_owner(false)?;
        }
        assert!(journal.owner_paused(&root));
        let mut recycled = root.clone();
        recycled.process.created ^= 1;
        assert!(!journal.owner_paused(&recycled));
        for _ in 0..2 {
            assert_eq!(journal.restore_visible(&root)?, Restore::Paused);
            assert!(!super::own_visibility(fixture.popup.0));
            assert!(super::marked(fixture.popup.0));
            assert!(super::marked(fixture.content.0));
        }
        if minimize {
            // SAFETY: Restore only our own tool window, keeping it inactive.
            let _ = unsafe { ShowWindow(fixture.root.0, SW_SHOWNOACTIVATE) };
        } else {
            fixture.show_owner(true)?;
        }
        assert!(!journal.owner_paused(&root));
        assert_eq!(journal.restore_visible(&root)?, Restore::Complete);
        assert!(!super::marked(fixture.popup.0));
        assert!(super::own_visibility(fixture.popup.0));
    }
    Ok(())
}

#[test]
#[ignore = "requires a Windows desktop"]
fn shutdown_never_shows_a_popup_without_its_owner() -> Result<()> {
    let _dpi = ThreadDpi::physical_pixels()?;
    let process = Process::for_test();
    let fixture = Fixture::new()?;
    let [_, popup, _, _] = fixture.snapshot(&process);
    let mut journal = Journal::new(&process);
    journal.hide(&popup)?;
    fixture.show_owner(false)?;
    assert!(journal.restore().is_err());
    drop(journal);
    assert!(!super::marked(fixture.popup.0));
    assert!(!super::own_visibility(fixture.popup.0));
    Ok(())
}

#[test]
#[ignore = "requires a Windows desktop"]
fn dpi_mismatch_does_not_count_as_a_successful_layout_change() -> Result<()> {
    let _dpi = ThreadDpi::physical_pixels()?;
    let process = Process::for_test();
    let fixture = Fixture::new()?;
    let [root, popup, slot, content] = fixture.snapshot(&process);
    let mut journal = Journal::new(&process);
    journal.hide(&popup)?;
    journal.hide(&slot)?;
    journal.expand(&content, slot.rect.bottom)?;
    // Simulate a baseline measured at a different DPI, without changing the display.
    journal.entries.last_mut().unwrap().original.dpi += 1;
    assert!(journal.restore_visible(&root).is_err());
    let [_, actual_popup, actual_slot, remaining] = fixture.snapshot(&process);
    assert_eq!(remaining.rect.bottom, slot.rect.bottom);
    assert_eq!((actual_popup, actual_slot), (popup, slot));
    assert!(!super::marked(fixture.content.0));
    Ok(())
}

#[test]
#[ignore = "requires a Windows desktop"]
fn rejects_mismatched_process_identity_and_destroyed_targets() -> Result<()> {
    let _dpi = ThreadDpi::physical_pixels()?;
    let process = Process::for_test();
    let fixture = Fixture::new()?;
    let original = fixture.snapshot(&process);
    let [_, popup, slot, content] = &original;
    let mut journal = Journal::new(&process);
    let mut wrong_pid = popup.clone();
    wrong_pid.process.pid ^= 1;
    assert!(journal.hide(&wrong_pid).is_err());
    let mut recycled_pid = content.clone();
    recycled_pid.process.created ^= 1;
    assert!(journal.expand(&recycled_pid, slot.rect.bottom).is_err());
    assert_eq!(fixture.snapshot(&process), original);

    drop(fixture.popup);
    assert!(journal.hide(popup).is_err());
    let _ = journal.restore();
    assert_eq!(read(fixture.slot.0, &process, true).as_ref(), Some(slot));
    assert_eq!(
        read(fixture.content.0, &process, true).as_ref(),
        Some(content)
    );
    Ok(())
}

#[test]
#[ignore = "requires a Windows desktop"]
fn an_uncommitted_entry_must_not_show_a_window_hidden_by_its_owner() -> Result<()> {
    let _dpi = ThreadDpi::physical_pixels()?;
    let process = Process::for_test();
    let fixture = Fixture::new()?;
    let [_, popup, _, _] = fixture.snapshot(&process);
    let mut journal = Journal::new(&process);
    journal.hide(&popup)?;
    // Simulate an owner hide between registration and an aborted write.
    journal.entries[0].committed = false;
    journal.restore()?;
    assert!(!super::marked(fixture.popup.0));
    assert!(!fixture.snapshot(&process)[1].visible);
    Ok(())
}
