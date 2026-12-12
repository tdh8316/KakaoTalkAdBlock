use windows::{
    Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WINDOW_STYLE, WS_CHILD, WS_POPUP,
        },
    },
    core::{Result, w},
};

use super::{Class, Observation, Process, Relation, ThreadDpi, TitleHint, id, scan, title_hint};

struct HiddenWindow(HWND);

impl HiddenWindow {
    fn new(style: WINDOW_STYLE, parent: Option<&Self>, size: (i32, i32)) -> Result<Self> {
        // SAFETY: STATIC is a built-in class. Both literals are NUL-terminated.
        // Any parent belongs to this test thread and outlives the created window.
        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!("private-fixture-caption"),
                style,
                0,
                0,
                size.0,
                size.1,
                parent.map(|window| window.0),
                None,
                None,
                None,
            )?
        };
        Ok(Self(hwnd))
    }
}

impl Drop for HiddenWindow {
    fn drop(&mut self) {
        // SAFETY: Only destroy this fixture's own window on its creating thread.
        // Reverse declaration order releases children and popups first.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

#[test]
#[ignore = "requires a Windows desktop"]
fn observes_hidden_children_and_owned_popup_until_destroyed() -> Result<()> {
    let _dpi = ThreadDpi::physical_pixels()?;
    let process = Process::for_test();
    let key = process.info.key;
    assert_eq!(key.pid, std::process::id());
    let processes = [process];
    let ids = {
        let root = HiddenWindow::new(WS_POPUP, None, (480, 360))?;
        let child = HiddenWindow::new(WS_CHILD, Some(&root), (320, 240))?;
        let grandchild = HiddenWindow::new(WS_CHILD, Some(&child), (160, 80))?;
        let popup = HiddenWindow::new(WS_POPUP, Some(&root), (240, 120))?;

        let mut report = Observation::default();
        scan(&processes, &mut report)?;
        let expected = [
            (id(root.0), Relation::TopLevel { owner: None }, (480, 360)),
            (
                id(child.0),
                Relation::Child { parent: id(root.0) },
                (320, 240),
            ),
            (
                id(grandchild.0),
                Relation::Child {
                    parent: id(child.0),
                },
                (160, 80),
            ),
            (
                id(popup.0),
                Relation::TopLevel {
                    owner: Some(id(root.0)),
                },
                (240, 120),
            ),
        ];
        for (handle, relation, size) in expected {
            let mut matches = report.windows.iter().filter(|w| w.id == handle);
            let window = matches.next().expect("fixture was not enumerated");
            assert!(matches.next().is_none(), "duplicate snapshot");
            assert_eq!(window.process, key);
            assert_eq!(window.relation, relation);
            assert!(!window.visible);
            assert!(window.class.eq_ignore_ascii_case("STATIC"));
            assert!(window.dpi > 0);
            let rect = window.rect;
            assert_eq!((rect.right - rect.left, rect.bottom - rect.top), size);
            assert_eq!(window.title, TitleHint::Unknown);
        }
        // STATIC skips caption reads. Also exercise the caption reader directly
        // on our own window and ensure an arbitrary string becomes just a hint.
        assert_eq!(title_hint(root.0, Class::Eva), TitleHint::Other);
        assert!(!format!("{report:?}").contains("private-fixture-caption"));
        expected.map(|(handle, _, _)| handle)
    };

    let mut after = Observation::default();
    scan(&processes, &mut after)?;
    assert!(after.windows.iter().all(|w| !ids.contains(&w.id)));
    Ok(())
}
