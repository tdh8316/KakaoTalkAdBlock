//! EVA bottom popup, main list and lock screen layouts.

use super::TitleHint;
use crate::cosmetic::discovery::{Image, ProcessInfo, Relation, WindowSnapshot};
#[cfg(any(windows, test))]
use crate::cosmetic::geometry::Rect;

const POPUP_PATH: [&str; 5] = [
    "Chrome_WidgetWin_0",
    "EVA_ChildWindow",
    "EVA_ChildWindow",
    "EVA_ChildWindow",
    "EVA_Window_Dblclk",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    List,
    Lock,
}

pub(crate) struct Controls<'a> {
    pub slot: &'a WindowSnapshot,
    pub content: &'a WindowSnapshot,
    pub view: View,
}

/// Identify the owned browser path and the two direct children of the
/// main window by role. Geometry alone cannot promote a browser to a banner.
pub(crate) fn owned_controls<'a>(
    process: ProcessInfo,
    main: &WindowSnapshot,
    path: &[&WindowSnapshot],
    windows: impl Iterator<Item = &'a WindowSnapshot>,
) -> Option<Controls<'a>> {
    if process.image != Image::KakaoTalk
        || process.version.is_none()
        || !process.standard_path
        || main.class != "EVA_Window_Dblclk"
        || main.relation != (Relation::TopLevel { owner: None })
        || !main.visible
        || !path.iter().map(|w| w.class.as_str()).eq(POPUP_PATH)
        || path.iter().any(|w| !w.visible)
    {
        return None;
    }

    let mut slot = None;
    let mut content = None;
    for child in windows.filter(|w| {
        w.visible && w.process == main.process && w.relation == Relation::Child { parent: main.id }
    }) {
        match (child.class.as_str(), child.title) {
            ("EVA_ChildWindow", TitleHint::Unknown) if slot.is_none() => slot = Some(child),
            ("EVA_ChildWindow", TitleHint::Other | TitleHint::OnlineMainView)
                if content.is_none() =>
            {
                content = Some((child, View::List))
            }
            // This class is intentionally not queried for text. Its visible
            // child hierarchy is verified separately before any mutation.
            ("EVA_ChildWindow_Dblclk", TitleHint::Unknown | TitleHint::LockModeView)
                if content.is_none() =>
            {
                content = Some((child, View::Lock))
            }
            _ => return None,
        }
    }
    let (content, view) = content?;
    Some(Controls {
        slot: slot?,
        content,
        view,
    })
}

// Cap scaling at 400% even for an implausible DPI reading.
#[cfg(any(windows, test))]
fn pixels(dip: u32, dpi: u32) -> u32 {
    (dip * dpi.min(384)).div_ceil(96)
}

/// Used for both detection and restoration. Reject detached popups even
/// if all three margins happen to be the same.
#[cfg(any(windows, test))]
pub(crate) fn aligned_bottom(main: &WindowSnapshot, band: &WindowSnapshot) -> bool {
    let outer = main.rect;
    let inner = band.rect;
    if main.dpi == 0
        || band.dpi == 0
        || !outer.is_valid()
        || !inner.is_valid()
        || !outer.contains(inner)
    {
        return false;
    }
    let dpi = main.dpi.max(band.dpi);
    let left = inner.left.abs_diff(outer.left);
    let right = outer.right.abs_diff(inner.right);
    let bottom = outer.bottom.abs_diff(inner.bottom);
    let largest = left.max(right).max(bottom);
    largest <= pixels(8, dpi) && largest - left.min(right).min(bottom) <= pixels(1, dpi)
}

#[cfg(any(windows, test))]
fn same_span(a: Rect, b: Rect, limit: u32) -> bool {
    a.left.abs_diff(b.left) <= limit && a.right.abs_diff(b.right) <= limit
}

#[cfg(any(windows, test))]
fn same_band(a: Rect, b: Rect, limit: u32) -> bool {
    a.is_valid()
        && same_span(a, b, limit)
        && a.top.abs_diff(b.top) <= limit
        && a.bottom.abs_diff(b.bottom) <= limit
}

/// Only check sizes after identifying separate, visible content and an
/// otherwise empty slot. All coordinates come from one physical-pixel scan.
#[cfg(any(windows, test))]
fn fits_layout(
    main: &WindowSnapshot,
    popup: &WindowSnapshot,
    path: &[&WindowSnapshot],
    slot: &WindowSnapshot,
    content: &WindowSnapshot,
) -> bool {
    let view = content.rect;
    if !aligned_bottom(main, popup)
        || !aligned_bottom(main, slot)
        || !view.is_valid()
        || !main.rect.contains(view)
    {
        return false;
    }

    let gap = pixels(1, main.dpi);
    let band = popup.rect;
    let area = slot.rect;
    let banner_height = area
        .bottom
        .abs_diff(area.top)
        .max(band.bottom.abs_diff(band.top));
    // Compare every nested rectangle to the popup itself. Comparing only
    // parent-child pairs would let the error grow with the depth of the path.
    let limit = pixels(1, main.dpi.max(popup.dpi));
    same_band(area, band, limit)
        && path
            .iter()
            .all(|w| same_band(w.rect, band, pixels(1, popup.dpi)))
        && same_span(view, area, gap)
        && view.bottom <= area.top.min(band.top)
        && area.top.abs_diff(view.bottom) <= gap
        && view.bottom.abs_diff(view.top) > banner_height
}

/// The popup may have narrow Afx borders along its sides and bottom.
/// Only allow these leaf controls, never a full browser or overlay.
#[cfg(any(windows, test))]
fn popup_edge(popup: &WindowSnapshot, child: &WindowSnapshot) -> bool {
    let band = popup.rect;
    let edge = child.rect;
    if !child.class.starts_with("Afx:")
        || child.title != TitleHint::Unknown
        || child.dpi != popup.dpi
        || !edge.is_valid()
        || !band.contains(edge)
    {
        return false;
    }
    // Allow rounding at the edges without increasing the thickness limit.
    let tolerance = pixels(1, popup.dpi);
    let limit = pixels(4, popup.dpi);
    (same_span(edge, band, tolerance)
        && edge.bottom.abs_diff(band.bottom) <= tolerance
        && edge.bottom.abs_diff(edge.top) <= limit)
        || (edge.top.abs_diff(band.top) <= tolerance
            && (edge.left.abs_diff(band.left) <= tolerance
                || edge.right.abs_diff(band.right) <= tolerance)
            && edge.right.abs_diff(edge.left) <= limit)
}

/// Match the separate lock panel using only classes and geometry. The
/// controls remain untouched and their text never enters a window snapshot.
#[cfg(any(windows, test))]
fn lock_panel<'a>(
    content: &WindowSnapshot,
    windows: impl Iterator<Item = &'a WindowSnapshot> + Clone,
) -> bool {
    let children = |id| {
        windows.clone().filter(move |w| {
            w.visible
                && w.process == content.process
                && w.relation == Relation::Child { parent: id }
        })
    };
    let mut panels = children(content.id);
    let Some(panel) = panels.next() else {
        return false;
    };
    if panels.next().is_some()
        || panel.class != "EVA_ChildWindow"
        || panel.title != TitleHint::Unknown
        || panel.dpi != content.dpi
        || !panel.rect.is_valid()
        || !content.rect.contains(panel.rect)
    {
        return false;
    }
    let mut fields = Vec::with_capacity(4);
    for field in children(panel.id) {
        if fields.len() == 4
            || field.class != "Edit"
            || field.dpi != panel.dpi
            || !field.rect.is_valid()
            || !panel.rect.contains(field.rect)
        {
            return false;
        }
        fields.push(field.rect);
    }
    fields.sort_unstable_by_key(|r| r.left);
    fields.len() == 4
        && fields.windows(2).all(|pair| {
            pair[0].right <= pair[1].left
                && pair[0].top == pair[1].top
                && pair[0].bottom == pair[1].bottom
        })
}

/// Confirm the active view and reject any extra content that hiding either
/// container would conceal, including a browser beside the known path.
#[cfg(any(windows, test))]
pub(crate) fn confirmed_controls<'a>(
    process: ProcessInfo,
    main: &WindowSnapshot,
    path: &[&WindowSnapshot],
    windows: impl Iterator<Item = &'a WindowSnapshot> + Clone,
) -> Option<Controls<'a>> {
    let controls = owned_controls(process, main, path, windows.clone())?;
    let Controls {
        slot,
        content,
        view,
    } = controls;
    let popup = *path.last()?;
    if slot.dpi != main.dpi
        || content.dpi != main.dpi
        || path
            .iter()
            .any(|w| w.dpi != popup.dpi || w.title != TitleHint::Unknown)
        || windows.clone().any(|w| {
            w.visible
                && w.process == main.process
                && w.title == TitleHint::LockModeView
                && w.id != content.id
        })
        || !matches!(main.title, TitleHint::Other | TitleHint::OnlineMainView)
    {
        return None;
    }
    let children = |id| {
        windows.clone().filter(move |w| {
            w.visible && w.process == main.process && w.relation == Relation::Child { parent: id }
        })
    };
    if children(slot.id).next().is_some() {
        return None;
    }
    let recognized = match view {
        View::List => children(content.id).any(|view| {
            view.class == "EVA_Window"
                && children(view.id).any(|child| {
                    child.class == "EVA_VH_ListControl_Dblclk" && child.rect.is_valid()
                })
        }),
        View::Lock => lock_panel(content, windows.clone()),
    };
    if !recognized {
        return None;
    }
    for (index, node) in path.iter().enumerate() {
        for child in children(node.id) {
            if index > 0 && child.id == path[index - 1].id {
                continue;
            }
            if node.id != popup.id
                || !popup_edge(popup, child)
                || children(child.id).next().is_some()
            {
                return None;
            }
        }
    }
    fits_layout(main, popup, path, slot, content).then_some(controls)
}
