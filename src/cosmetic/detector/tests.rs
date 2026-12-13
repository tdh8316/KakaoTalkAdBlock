use super::*;
use crate::cosmetic::{
    discovery::{Image, ProcessKey},
    geometry::{BottomBand, Rect},
    profiles::TitleHint,
};

const CLIENT: ProcessInfo = ProcessInfo {
    key: ProcessKey {
        pid: 10,
        created: 100,
    },
    image: Image::KakaoTalk,
    version: Some([1, 0, 0, 1]),
    standard_path: true,
};

const FIXTURE: Layout = Layout {
    image: Image::KakaoTalk,
    version: [1, 0, 0, 1],
    classes: &["Qt6QWindowIcon", "Chrome_WidgetWin_0", "Chrome_WidgetWin_1"],
    title: TitleHint::AdFit,
    content_class: "Qt6QWindowIcon",
    content_title: TitleHint::OnlineMainView,
    limits: BottomBand {
        min_width_percent: 90,
        max_height_percent: 20,
        max_gap_dip: 0,
        min_content_dip: 200,
        padding_dip: 0,
    },
};

fn window(
    id: usize,
    parent: usize,
    class: &str,
    title: TitleHint,
    top: i32,
    bottom: i32,
) -> WindowSnapshot {
    WindowSnapshot {
        id: WindowId(id),
        process: CLIENT.key,
        relation: if parent == 0 {
            Relation::TopLevel { owner: None }
        } else {
            Relation::Child {
                parent: WindowId(parent),
            }
        },
        class: class.into(),
        title,
        rect: Rect {
            left: -200,
            top,
            right: 200,
            bottom,
        },
        dpi: 144,
        visible: true,
        style_visible: true,
    }
}

fn qt_fixture() -> Vec<WindowSnapshot> {
    vec![
        window(1, 0, "Qt6QWindowIcon", TitleHint::Other, 0, 800),
        window(2, 1, "Qt6QWindowIcon", TitleHint::OnlineMainView, 0, 700),
        window(3, 1, "Chrome_WidgetWin_0", TitleHint::Unknown, 700, 800),
        window(4, 3, "Chrome_WidgetWin_1", TitleHint::AdFit, 700, 800),
    ]
}

fn classify(windows: &[WindowSnapshot]) -> Detection {
    Detector::new(CLIENT, windows).evaluate(WindowId(4), &[FIXTURE])
}

#[test]
fn a_synthetic_profile_only_confirms_the_matching_leaf() {
    let windows = qt_fixture();
    let detector = Detector::new(CLIENT, &windows);
    assert_eq!(classify(&windows), Detection::ConfirmedAd);
    for w in &windows[..3] {
        assert_ne!(detector.evaluate(w.id, &[FIXTURE]), Detection::ConfirmedAd);
    }
    // The fixture profile is never available to the observer.
    assert_eq!(detector.detect(WindowId(4)), Detection::SuspectedAd);
    assert!(VERIFIED.is_empty());
}

#[test]
fn unknown_and_normal_webviews_do_not_count_as_ads() {
    let mut windows = qt_fixture();
    windows[3].title = TitleHint::Other;
    assert_eq!(classify(&windows), Detection::NotAd);
    windows[3].title = TitleHint::Unknown;
    assert_eq!(classify(&windows), Detection::UnsupportedLayout);
    windows[3].title = TitleHint::Moment;
    assert_eq!(classify(&windows), Detection::SuspectedAd);
}

#[test]
fn caption_matching_is_exact_and_drops_unrecognized_text() {
    for (raw, expected) in [
        ("", TitleHint::Unknown),
        ("MOMENT 광고", TitleHint::Moment),
        ("MOMENT 광고 외", TitleHint::Other),
        ("AdFit NAS Advertisement", TitleHint::AdFit),
        ("OnlineMainView", TitleHint::OnlineMainView),
        ("LockModeView", TitleHint::LockModeView),
        ("private fixture", TitleHint::Other),
    ] {
        assert_eq!(
            TitleHint::from_utf16(&raw.encode_utf16().collect::<Vec<_>>()),
            expected
        );
    }
}

#[test]
fn rejects_foreign_recycled_missing_and_cyclic_handles() {
    let mut windows = qt_fixture();
    windows[2].process.pid += 1;
    assert_eq!(classify(&windows), Detection::UnsupportedLayout);
    windows[2].process = CLIENT.key;
    windows[3].process.created += 1;
    assert_eq!(classify(&windows), Detection::UnsupportedLayout);
    let mut windows = qt_fixture();
    windows.push(windows[2].clone());
    assert_eq!(classify(&windows), Detection::UnsupportedLayout);
    windows.pop();
    windows[2].relation = Relation::Child {
        parent: WindowId(4),
    };
    assert_eq!(classify(&windows), Detection::UnsupportedLayout);
    windows.remove(2);
    assert_eq!(classify(&windows), Detection::UnsupportedLayout);
}

#[test]
fn owner_is_never_substituted_for_a_parent() {
    let mut windows = qt_fixture();
    windows[2].relation = Relation::TopLevel {
        owner: Some(WindowId(1)),
    };
    assert_eq!(classify(&windows), Detection::SuspectedAd);
    windows[2].relation = Relation::TopLevel {
        owner: Some(WindowId(88)),
    };
    assert_eq!(classify(&windows), Detection::UnsupportedLayout);
}

#[test]
fn new_or_unknown_builds_do_not_inherit_a_profile() {
    let windows = qt_fixture();
    for process in [
        ProcessInfo {
            version: None,
            ..CLIENT
        },
        ProcessInfo {
            version: Some([1, 0, 0, 2]),
            ..CLIENT
        },
        ProcessInfo {
            image: Image::KakaoTalkUi,
            ..CLIENT
        },
        ProcessInfo {
            standard_path: false,
            ..CLIENT
        },
    ] {
        assert_eq!(
            Detector::new(process, &windows).evaluate(WindowId(4), &[FIXTURE]),
            Detection::SuspectedAd
        );
    }
}

#[test]
fn ambiguous_content_and_unsafe_layouts_prevent_confirmation() {
    let mut windows = qt_fixture();
    windows[1].rect.bottom = 701;
    assert_eq!(classify(&windows), Detection::SuspectedAd);
    windows[1].rect.bottom = 700;
    windows[3].dpi = 192;
    assert_eq!(classify(&windows), Detection::SuspectedAd);
    windows[3].dpi = 144;
    windows[2].rect.top += 1;
    assert_eq!(classify(&windows), Detection::SuspectedAd);
    windows[2].rect.top -= 1;
    windows[2].visible = false;
    assert_eq!(classify(&windows), Detection::SuspectedAd);
    windows[2].visible = true;
    windows.push(WindowSnapshot {
        id: WindowId(8),
        ..windows[1].clone()
    });
    assert_eq!(classify(&windows), Detection::SuspectedAd);
    windows[0].class = "Other".to_string();
    assert_eq!(classify(&windows), Detection::UnsupportedLayout);
}

// Synthetic layout with different DPI values for the owner and popup.
fn eva_fixture() -> Vec<WindowSnapshot> {
    let mut windows = vec![
        window(1, 0, "EVA_Window_Dblclk", TitleHint::Other, 0, 900),
        window(2, 1, "EVA_ChildWindow", TitleHint::Other, 50, 730),
        window(3, 1, "EVA_ChildWindow", TitleHint::Unknown, 732, 899),
        window(4, 0, "EVA_Window_Dblclk", TitleHint::Unknown, 732, 899),
        window(5, 4, "EVA_ChildWindow", TitleHint::Unknown, 732, 899),
        window(6, 5, "EVA_ChildWindow", TitleHint::Unknown, 732, 899),
        window(7, 6, "EVA_ChildWindow", TitleHint::Unknown, 732, 899),
        window(8, 7, "Chrome_WidgetWin_0", TitleHint::Unknown, 732, 899),
    ];
    windows[0].rect.left -= 1;
    windows[0].rect.right += 1;
    windows[3].relation = Relation::TopLevel {
        owner: Some(WindowId(1)),
    };
    for w in &mut windows[3..] {
        w.dpi = 192;
    }
    windows
}

fn confirmed_list() -> Vec<WindowSnapshot> {
    let mut windows = eva_fixture();
    windows.push(window(9, 2, "EVA_Window", TitleHint::Other, 50, 730));
    windows.push(window(
        10,
        9,
        "EVA_VH_ListControl_Dblclk",
        TitleHint::Unknown,
        90,
        730,
    ));
    windows
}

fn locked_view() -> Vec<WindowSnapshot> {
    let mut windows = eva_fixture();
    windows[1] = window(2, 1, "EVA_ChildWindow_Dblclk", TitleHint::Unknown, 50, 730);
    windows.push(window(
        9,
        2,
        "EVA_ChildWindow",
        TitleHint::Unknown,
        240,
        360,
    ));
    for (index, left) in [-95, -45, 5, 55].into_iter().enumerate() {
        let mut edit = window(10 + index, 9, "Edit", TitleHint::Unknown, 280, 320);
        edit.rect.left = left;
        edit.rect.right = left + 40;
        windows.push(edit);
    }
    windows
}

fn hide_eva_banner(windows: &mut [WindowSnapshot]) {
    for w in &mut windows[2..8] {
        w.visible = false;
    }
    windows[2].style_visible = false;
    windows[3].style_visible = false;
}

const EVA_CLIENT: ProcessInfo = ProcessInfo {
    version: Some([1, 2, 3, 4]),
    ..CLIENT
};

#[test]
fn requires_checked_image_and_exact_owned_list_layout() {
    let windows = confirmed_list();
    let leaf = WindowId(8);
    assert_eq!(
        Detector::new(EVA_CLIENT, &windows).detect(leaf),
        Detection::SuspectedAd
    );
    let detector = Detector::for_checked_image(EVA_CLIENT, &windows);
    assert_eq!(detector.detect(leaf), Detection::ConfirmedAd);
    let banner = detector.banner().unwrap();
    assert!(banner.expands_list());
    assert_eq!(
        (
            banner.main.id,
            banner.popup.id,
            banner.content.id,
            banner.slot.id
        ),
        (WindowId(1), WindowId(4), WindowId(2), WindowId(3))
    );
    // A different client version still needs the same exact layout.
    assert!(
        Detector::for_checked_image(CLIENT, &windows)
            .banner()
            .is_some()
    );
    for unknown in [
        ProcessInfo {
            version: None,
            ..CLIENT
        },
        ProcessInfo {
            standard_path: false,
            ..CLIENT
        },
        ProcessInfo {
            image: Image::KakaoTalkUi,
            ..CLIENT
        },
    ] {
        assert!(
            Detector::for_checked_image(unknown, &windows)
                .banner()
                .is_none()
        );
    }
}

#[test]
fn refuses_a_hidden_list_lock_mode_or_ambiguous_sibling() {
    let rejected = |w: &[WindowSnapshot]| {
        assert!(
            Detector::for_checked_image(EVA_CLIENT, w)
                .banner()
                .is_none()
        )
    };
    let mut windows = confirmed_list();
    for index in 0..windows.len() {
        windows[index].visible = false;
        rejected(&windows);
        windows[index].visible = true;
    }
    windows[1].title = TitleHint::LockModeView;
    rejected(&windows);
    windows[1].title = TitleHint::Other;
    windows.push(window(
        11,
        1,
        "EVA_ChildWindow",
        TitleHint::Unknown,
        690,
        820,
    ));
    rejected(&windows);
    windows.pop();
    windows[1].rect.bottom -= 20;
    rejected(&windows);
    windows[1].rect.bottom += 20;
    windows[2].dpi = 192;
    rejected(&windows);
}

#[test]
fn a_visible_nested_lock_view_vetoes_the_list_even_during_a_transition() {
    let mut windows = confirmed_list();
    let allowed = |w: &[WindowSnapshot]| {
        Detector::for_checked_image(EVA_CLIENT, w)
            .banner()
            .is_some()
    };
    windows[8].title = TitleHint::LockModeView;
    assert!(!allowed(&windows));
    windows[8].title = TitleHint::Other;
    windows.push(window(
        11,
        2,
        "EVA_Window",
        TitleHint::LockModeView,
        50,
        730,
    ));
    assert!(!allowed(&windows));
    windows[10].visible = false;
    assert!(allowed(&windows));
}

#[test]
fn locked_view_hides_only_the_banner_and_rechecks_the_unchanged_panel() {
    for title in [TitleHint::Unknown, TitleHint::LockModeView] {
        let mut windows = locked_view();
        windows[1].title = title;
        let detector = Detector::for_checked_image(EVA_CLIENT, &windows);
        let banner = detector.banner().unwrap();
        assert!(!banner.expands_list());
        assert_eq!(detector.detect(WindowId(8)), Detection::ConfirmedAd);
        assert_eq!(
            (banner.popup.id, banner.slot.id),
            (WindowId(4), WindowId(3))
        );
        assert!(!banner.matches_applied(EVA_CLIENT, windows.clone()));

        let mut applied = windows.clone();
        hide_eva_banner(&mut applied);
        assert!(banner.matches_applied(EVA_CLIENT, applied.clone()));
        applied[1].rect.bottom = banner.slot.rect.bottom;
        assert!(!banner.matches_applied(EVA_CLIENT, applied.clone()));
        applied[1].rect = banner.content.rect;
        applied.pop();
        assert!(!banner.matches_applied(EVA_CLIENT, applied));
    }
}

#[test]
fn lock_detection_requires_a_complete_separate_row_of_four_edits() {
    #[track_caller]
    fn reject(change: fn(&mut Vec<WindowSnapshot>)) {
        let mut windows = locked_view();
        change(&mut windows);
        assert!(!approved(&windows));
    }
    reject(|w| w[1].class = "EVA_ChildWindow".into());
    reject(|w| w[9].class = "Static".into());
    reject(|w| w[9].visible = false);
    reject(|w| w[9].dpi += 1);
    reject(|w| w[9].rect = w[10].rect);
    reject(|w| {
        w[9].rect.top = 320;
        w[9].rect.bottom = 360;
    });
    reject(|w| w[9].rect.top = w[8].rect.top - 1);
    reject(|w| w[9].process.pid += 1);
    reject(|w| w.push(window(14, 9, "Edit", TitleHint::Unknown, 280, 320)));
    reject(|w| w.push(window(14, 3, "Edit", TitleHint::Unknown, 750, 790)));
}

#[test]
fn switching_from_lock_to_list_invalidates_the_previous_banner() {
    let mut windows = locked_view();
    let mut list = window(14, 1, "EVA_ChildWindow", TitleHint::OnlineMainView, 50, 730);
    list.visible = false;
    windows.push(list);
    let detector = Detector::for_checked_image(EVA_CLIENT, &windows);
    let locked = detector.banner().unwrap();
    let mut mixed = windows.clone();
    mixed.last_mut().unwrap().visible = true;
    assert!(!approved(&mixed));

    let mut unlocked = confirmed_list();
    let normal = Detector::for_checked_image(EVA_CLIENT, &unlocked);
    let list = normal.banner().unwrap().clone();
    hide_eva_banner(&mut unlocked);
    unlocked[1].rect.bottom = list.slot.rect.bottom;
    assert!(list.matches_applied(EVA_CLIENT, unlocked.clone()));
    assert!(!locked.matches_applied(EVA_CLIENT, unlocked));
}

#[test]
fn normal_web_content_must_not_share_a_popup_that_will_be_hidden() {
    let mut windows = confirmed_list();
    windows.push(window(
        11,
        9,
        "Chrome_WidgetWin_1",
        TitleHint::Other,
        90,
        730,
    ));
    let detector = Detector::for_checked_image(EVA_CLIENT, &windows);
    assert_eq!(detector.detect(WindowId(8)), Detection::ConfirmedAd);
    assert_eq!(detector.detect(WindowId(11)), Detection::NotAd);
    // An extra browser under either container would disappear along with it.
    windows[10].rect = windows[2].rect;
    for parent in 3..=8 {
        windows[10].relation = Relation::Child {
            parent: WindowId(parent),
        };
        assert!(
            Detector::for_checked_image(EVA_CLIENT, &windows)
                .banner()
                .is_none()
        );
    }
    windows.pop();
    windows[7].title = TitleHint::Other;
    assert!(
        Detector::for_checked_image(EVA_CLIENT, &windows)
            .banner()
            .is_none()
    );
}

#[test]
fn only_narrow_popup_edges_without_visible_descendants_are_allowed() {
    let mut windows = confirmed_list();
    let band = windows[3].rect;
    for (id, rect) in [
        (
            11,
            Rect {
                top: band.bottom - 8,
                ..band
            },
        ),
        (
            12,
            Rect {
                right: band.left + 8,
                bottom: band.bottom - 8,
                ..band
            },
        ),
        (
            13,
            Rect {
                left: band.right - 8,
                bottom: band.bottom - 8,
                ..band
            },
        ),
    ] {
        windows.push(WindowSnapshot {
            rect,
            dpi: 192,
            ..window(id, 4, "Afx:00400000:0", TitleHint::Unknown, 732, 899)
        });
    }
    let banner = Detector::for_checked_image(EVA_CLIENT, &windows)
        .banner()
        .unwrap()
        .clone();
    let mut applied = windows.clone();
    for w in &mut applied {
        if (3..=8).contains(&w.id.0) || w.id.0 >= 11 {
            w.visible = false;
        }
    }
    applied[1].rect.bottom = band.bottom;
    applied[2].style_visible = false;
    applied[3].style_visible = false;
    assert!(banner.matches_applied(EVA_CLIENT, applied));
    windows[10].rect.left += 2;
    windows[11].rect.top += 1;
    assert!(approved(&windows));
    windows[10].rect.left += 1;
    assert!(!approved(&windows));
    windows[10].rect.left -= 3;
    windows[10].rect.top -= 1;
    assert!(
        Detector::for_checked_image(EVA_CLIENT, &windows)
            .banner()
            .is_none()
    );
    windows[10].rect.top += 1;
    windows.push(window(
        14,
        11,
        "Chrome_WidgetWin_1",
        TitleHint::Other,
        891,
        899,
    ));
    assert!(
        Detector::for_checked_image(EVA_CLIENT, &windows)
            .banner()
            .is_none()
    );
}

#[test]
fn vacant_slot_missing_browser_and_incomplete_containers_are_never_modified() {
    for index in 2..=7 {
        let mut windows = confirmed_list();
        windows.remove(index);
        assert!(
            Detector::for_checked_image(EVA_CLIENT, &windows)
                .banner()
                .is_none()
        );
    }
    let mut windows = confirmed_list();
    windows.truncate(3);
    assert!(
        Detector::for_checked_image(EVA_CLIENT, &windows)
            .banner()
            .is_none()
    );
}

fn approved(windows: &[WindowSnapshot]) -> bool {
    Detector::for_checked_image(EVA_CLIENT, windows)
        .banner()
        .is_some()
}

#[test]
fn compact_lists_use_the_available_content_instead_of_a_window_height_ratio() {
    let mut windows = confirmed_list();
    // A 100px banner in a 350px window.
    windows[0].rect.bottom = 350;
    for w in &mut windows[2..8] {
        w.rect.top = 249;
        w.rect.bottom = 349;
    }
    for index in [1, 8, 9] {
        windows[index].rect.bottom = 249;
    }
    assert!(approved(&windows));
    windows[1].rect.top = 149;
    assert!(!approved(&windows));
    windows[1].rect.top = 50;
    windows[1].rect.bottom = 250;
    assert!(!approved(&windows));
    windows[1].rect.bottom = 249;
    windows[3].rect.top -= 1;
    assert!(!approved(&windows));
}

#[test]
fn compact_and_wide_layouts_still_require_a_list_without_lock_or_extra_web_content() {
    for (width, height, banner) in [(270, 320, 100), (480, 720, 90), (1120, 1800, 220)] {
        let mut windows = confirmed_list();
        let slot_top = height - 1 - banner;
        for w in &mut windows {
            w.rect.right = w.rect.left + width;
            match w.id.0 {
                1 => {
                    w.rect.right += 3;
                    w.rect.bottom = height;
                }
                3..=8 => {
                    w.rect.top = slot_top;
                    w.rect.bottom = height - 1;
                }
                _ => w.rect.bottom = slot_top - 1,
            }
        }
        windows[7].rect.left += 1;
        assert!(approved(&windows));
        windows[8].title = TitleHint::LockModeView;
        assert!(!approved(&windows));
        windows[8].title = TitleHint::Other;
        windows[9].visible = false;
        assert!(!approved(&windows));
        windows[9].visible = true;
        windows.push(WindowSnapshot {
            id: WindowId(11),
            title: TitleHint::Other,
            ..windows[7].clone()
        });
        assert!(!approved(&windows));
    }
}

#[test]
fn eva_rounding_is_bounded_at_each_scale_and_does_not_accumulate() {
    for (dpi, px) in [
        (96, 1),
        (120, 2),
        (144, 2),
        (168, 2),
        (192, 2),
        (240, 3),
        (288, 3),
        (384, 4),
    ] {
        let mut windows = confirmed_list();
        for w in &mut windows {
            w.dpi = dpi;
            w.rect.left -= 1700;
            w.rect.right -= 1700;
        }
        windows[2].rect.top += 1;
        windows[1].rect.bottom = windows[2].rect.top - px;
        windows[0].rect.right += px;
        windows[0].rect.bottom += px;
        windows[1].rect.left += px;
        windows[7].rect.left += px;
        assert!(approved(&windows), "dpi={dpi}");
        for index in [0, 1, 2, 7] {
            let old = windows[index].rect;
            match index {
                0 => windows[index].rect.right += 1,
                1 | 7 => windows[index].rect.left += 1,
                2 => windows[index].rect.bottom -= px + 1,
                _ => unreachable!(),
            }
            assert!(!approved(&windows), "dpi={dpi}, index={index}");
            windows[index].rect = old;
        }
        // Even a series of small steps cannot move the browser off the popup.
        let popup_left = windows[3].rect.left;
        for (step, child) in windows[4..8].iter_mut().enumerate() {
            child.rect.left = popup_left + (step as i32 + 1) * px;
        }
        assert!(!approved(&windows));
    }
}

#[test]
fn mixed_dpi_keeps_the_owner_slot_and_popup_as_separate_bounds() {
    let mut windows = confirmed_list();
    windows[0].rect.bottom += 1;
    windows[2].rect.bottom -= 1;
    windows[7].rect.top += 2;
    assert!(approved(&windows));
    assert_eq!(
        Detector::new(EVA_CLIENT, &windows).detect(WindowId(8)),
        Detection::SuspectedAd
    );
    let banner = Detector::for_checked_image(EVA_CLIENT, &windows)
        .banner()
        .unwrap()
        .clone();
    for w in &mut windows[2..8] {
        w.visible = false;
    }
    windows[2].style_visible = false;
    windows[3].style_visible = false;
    windows[1].rect.bottom = banner.slot.rect.bottom;
    assert!(banner.matches_applied(EVA_CLIENT, windows.clone()));
    windows[1].rect.bottom = banner.popup.rect.bottom;
    assert!(!banner.matches_applied(EVA_CLIENT, windows));
}

#[test]
fn eva_bounds_cannot_leave_the_owner_or_float_in_the_middle() {
    let mut windows = confirmed_list();
    windows[0].rect.bottom = windows[2].rect.bottom - 1;
    assert!(!approved(&windows));
    windows = confirmed_list();
    windows[0].rect.left = -300;
    windows[0].rect.right = 300;
    windows[0].rect.bottom = 999;
    assert!(!approved(&windows));
    windows = confirmed_list();
    windows[4].rect.right = i32::MAX;
    assert!(!approved(&windows));
    windows[4].rect.right = i32::MIN;
    assert!(!approved(&windows));
}

#[test]
fn eva_rechecks_the_content_gap_and_popup_dpi_after_a_monitor_move() {
    for dpi in [96u32, 120, 144, 168, 192] {
        let mut windows = confirmed_list();
        for w in &mut windows {
            w.rect.left -= 1700;
            w.rect.right -= 1700;
            w.rect.top -= 1200;
            w.rect.bottom -= 1200;
            if !(4..=8).contains(&w.id.0) {
                w.dpi = dpi;
            }
        }
        let allowed = |w: &[WindowSnapshot]| {
            Detector::for_checked_image(EVA_CLIENT, w)
                .banner()
                .is_some()
        };
        windows[1].rect.bottom = windows[2].rect.top - dpi.div_ceil(96) as i32;
        assert!(allowed(&windows));
        windows[1].rect.bottom -= 1;
        assert!(!allowed(&windows));
        windows[1].rect.bottom += 1;
        windows[5].dpi = 0;
        assert!(!allowed(&windows));
        windows[5].dpi = 144;
        assert!(!allowed(&windows));
    }
}

#[test]
fn an_active_session_rechecks_the_list_and_lock_state() {
    let mut applied = confirmed_list();
    let banner = Detector::for_checked_image(EVA_CLIENT, &applied)
        .banner()
        .unwrap()
        .clone();
    for w in &mut applied[2..8] {
        w.visible = false;
    }
    applied[1].rect.bottom = applied[2].rect.bottom;
    applied[2].style_visible = false;
    applied[3].style_visible = false;
    assert!(banner.matches_applied(EVA_CLIENT, applied.clone()));
    applied[0].title = TitleHint::LockModeView;
    assert!(!banner.matches_applied(EVA_CLIENT, applied.clone()));
    applied[0].title = TitleHint::Other;
    applied[3].visible = true;
    assert!(!banner.matches_applied(EVA_CLIENT, applied.clone()));
    applied[3].visible = false;
    applied.pop();
    assert!(!banner.matches_applied(EVA_CLIENT, applied));
}

#[test]
fn detects_new_content_even_when_a_hidden_ancestor_masks_its_visibility() {
    let mut windows = confirmed_list();
    let banner = Detector::for_checked_image(EVA_CLIENT, &windows)
        .banner()
        .unwrap()
        .clone();
    for w in &mut windows[2..8] {
        w.visible = false;
    }
    windows[2].style_visible = false;
    windows[3].style_visible = false;
    windows[1].rect.bottom = windows[2].rect.bottom;
    for parent in 3..=8 {
        let mut extra = window(11, parent, "Chrome_WidgetWin_1", TitleHint::Other, 732, 899);
        extra.visible = false;
        windows.push(extra);
        assert!(!banner.matches_applied(EVA_CLIENT, windows.clone()));
        windows.last_mut().unwrap().style_visible = false;
        assert!(banner.matches_applied(EVA_CLIENT, windows.clone()));
        windows.pop();
    }
    windows[7].style_visible = false;
    assert!(!banner.matches_applied(EVA_CLIENT, windows));
}

#[test]
fn different_versions_without_identity_checks_remain_candidates() {
    let windows = eva_fixture();
    let detector = Detector::new(EVA_CLIENT, &windows);
    for w in &windows[..7] {
        assert_eq!(detector.detect(w.id), Detection::NotAd);
    }
    assert_eq!(detector.detect(WindowId(8)), Detection::SuspectedAd);
    assert_eq!(
        Detector::new(CLIENT, &windows).detect(WindowId(8)),
        Detection::SuspectedAd
    );
}

#[test]
fn a_browser_alone_does_not_identify_an_eva_ad() {
    let process = EVA_CLIENT;
    let check = |windows: &[WindowSnapshot]| {
        assert_eq!(
            Detector::new(process, windows).detect(WindowId(8)),
            Detection::UnsupportedLayout
        );
        assert!(!approved(windows));
    };
    for i in 0..8 {
        let mut windows = eva_fixture();
        windows[i].visible = false;
        check(&windows);
    }
    let mut windows = eva_fixture();
    windows[3].relation = Relation::Child {
        parent: WindowId(1),
    };
    check(&windows);
}

#[test]
fn a_structural_match_is_only_a_candidate_when_layout_checks_fail() {
    for index in [1, 2, 7] {
        let mut windows = confirmed_list();
        windows[index].rect.top += 10;
        if index == 1 {
            windows[index].rect.bottom += 10;
        }
        let detector = Detector::for_checked_image(EVA_CLIENT, &windows);
        assert_eq!(detector.detect(WindowId(8)), Detection::SuspectedAd);
        assert!(detector.banner().is_none());
    }
}
