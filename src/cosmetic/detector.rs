//! Evaluation uses one immutable snapshot. There are no Win32 calls here.
use std::collections::HashMap;

use super::{
    discovery::{ProcessInfo, Relation, WindowId, WindowSnapshot},
    geometry::visible_height,
    profiles::{Class, Layout, TitleHint, VERIFIED, eva},
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detection {
    ConfirmedAd,
    SuspectedAd,
    NotAd,
    UnsupportedLayout,
}

/// Owned evidence from a single scan, independent of mutable HWNDs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Banner {
    pub main: WindowSnapshot,
    pub popup: WindowSnapshot,
    pub slot: WindowSnapshot,
    pub content: WindowSnapshot,
    view: eva::View,
    pub browser: WindowId,
    pub descendants: Vec<WindowSnapshot>,
}

#[cfg(any(windows, test))]
impl Banner {
    pub(crate) fn expands_list(&self) -> bool {
        self.view == eva::View::List
    }

    pub(crate) fn matches_applied(
        &self,
        info: ProcessInfo,
        mut windows: Vec<WindowSnapshot>,
    ) -> bool {
        // Reconstruct effective visibility in a copy. A newly displayed
        // sibling inherits the popup's hidden state, so restoring only the
        // old browser path in the snapshot would miss it.
        let mut children = HashMap::<WindowId, Vec<usize>>::new();
        for (index, w) in windows.iter_mut().enumerate() {
            if w.process != info.key {
                continue;
            }
            if let Relation::Child { parent } = w.relation {
                children.entry(parent).or_default().push(index);
            }
            if w.id == self.popup.id || w.id == self.slot.id {
                if w.visible || w.style_visible {
                    return false;
                }
                w.visible = true;
                w.style_visible = true;
            } else if w.id == self.content.id && self.expands_list() {
                if w.rect.bottom != self.slot.rect.bottom {
                    return false;
                }
                w.rect.bottom = self.content.rect.bottom;
            }
        }
        let mut pending = vec![self.slot.id, self.popup.id];
        while let Some(parent) = pending.pop() {
            for index in children.remove(&parent).into_iter().flatten() {
                let w = &mut windows[index];
                if w.visible {
                    return false;
                }
                if w.style_visible {
                    w.visible = true;
                    pending.push(w.id);
                }
            }
        }
        Detector::for_checked_image(info, &windows).banner() == Some(self)
    }
}

pub struct Detector<'a> {
    process: ProcessInfo,
    approved: Option<Banner>,
    // A duplicate handle in one scan is ambiguous, even if the PID is unchanged.
    windows: HashMap<WindowId, Option<&'a WindowSnapshot>>,
}

impl<'a> Detector<'a> {
    pub fn new(process: ProcessInfo, windows: &'a [WindowSnapshot]) -> Self {
        let mut index = HashMap::new();
        for window in windows {
            index
                .entry(window.id)
                .and_modify(|entry| *entry = None)
                .or_insert(Some(window));
        }
        Self {
            process,
            approved: None,
            windows: index,
        }
    }

    pub fn detect(&self, id: WindowId) -> Detection {
        if self.approved.as_ref().is_some_and(|b| b.browser == id) {
            return Detection::ConfirmedAd;
        }
        self.evaluate(id, VERIFIED)
    }

    /// Only call this after checking the process image and its identity.
    #[cfg(any(windows, test))]
    pub(crate) fn for_checked_image(process: ProcessInfo, windows: &'a [WindowSnapshot]) -> Self {
        let mut detector = Self::new(process, windows);
        detector.approved = detector.find_banner();
        detector
    }

    #[cfg(any(windows, test))]
    pub(crate) fn banner(&self) -> Option<&Banner> {
        self.approved.as_ref()
    }

    #[cfg(any(windows, test))]
    fn find_banner(&self) -> Option<Banner> {
        if self.windows.values().any(Option::is_none) {
            return None;
        }
        let mut matches = self.windows.values().flatten().filter_map(|leaf| {
            if leaf.class != "Chrome_WidgetWin_0" || !leaf.visible {
                return None;
            }
            let path = self.ancestry(leaf.id)?;
            let popup = *path.last()?;
            let Relation::TopLevel { owner: Some(id) } = popup.relation else {
                return None;
            };
            let main = self.get(id)?;
            let controls = eva::confirmed_controls(
                self.process,
                main,
                &path,
                self.windows.values().filter_map(|w| *w),
            )?;
            Some(Banner {
                main: main.clone(),
                popup: popup.clone(),
                slot: controls.slot.clone(),
                content: controls.content.clone(),
                view: controls.view,
                browser: leaf.id,
                descendants: path.into_iter().rev().skip(1).cloned().collect(),
            })
        });
        let banner = matches.next()?;
        matches.next().is_none().then_some(banner)
    }

    fn get(&self, id: WindowId) -> Option<&'a WindowSnapshot> {
        let window = self.windows.get(&id).copied().flatten()?;
        (id.0 != 0 && window.process == self.process.key).then_some(window)
    }

    // Walk parent edges only. A popup can have an owner without being a child.
    fn ancestry(&self, id: WindowId) -> Option<Vec<&'a WindowSnapshot>> {
        let mut path = Vec::new();
        let mut current = self.get(id)?;
        loop {
            if path.len() >= self.windows.len() {
                return None;
            }
            path.push(current);
            match current.relation {
                Relation::TopLevel { .. } => return Some(path),
                Relation::Child { parent } => current = self.get(parent)?,
            }
        }
    }

    fn evaluate(&self, id: WindowId, layouts: &[Layout]) -> Detection {
        use Detection::*;
        let Some(path) = self.ancestry(id) else {
            return UnsupportedLayout;
        };
        let target = path[0];
        let root = path[path.len() - 1];
        let owner = match root.relation {
            Relation::TopLevel { owner: Some(id) } => match self.get(id) {
                Some(w) if w.id != root.id && matches!(w.relation, Relation::TopLevel { .. }) => {
                    Some(w)
                }
                _ => return UnsupportedLayout,
            },
            _ => None,
        };
        if !matches!(
            Class::identify(&owner.unwrap_or(root).class),
            Class::Eva | Class::Qt6
        ) {
            return UnsupportedLayout;
        }
        if let Some(owner) = owner
            && eva::owned_controls(
                self.process,
                owner,
                &path,
                self.windows.values().filter_map(|w| *w),
            )
            .is_some()
        {
            return SuspectedAd;
        }
        if !target.title.is_ad_hint() {
            if target.title == TitleHint::Unknown
                && Class::identify(&target.class) == Class::Chromium
            {
                return UnsupportedLayout;
            }
            return NotAd;
        }
        if owner.is_some()
            || path.len() < 2
            || !self.process.standard_path
            || path
                .windows(2)
                .any(|pair| !pair[1].rect.contains(pair[0].rect))
            || path
                .iter()
                .any(|w| !w.visible || w.dpi == 0 || w.dpi != root.dpi || !w.rect.is_valid())
        {
            return SuspectedAd;
        }
        for layout in layouts {
            if Some(layout.version) != self.process.version
                || layout.image != self.process.image
                || layout.title != target.title
                || !path
                    .iter()
                    .rev()
                    .map(|w| w.class.as_str())
                    .eq(layout.classes.iter().copied())
            {
                continue;
            }
            let mut content = self.windows.values().flatten().filter(|w| {
                w.relation == Relation::Child { parent: root.id }
                    && w.class == layout.content_class
                    && w.title == layout.content_title
            });
            if let Some(view) = content.next()
                && content.next().is_none()
                && view.process == self.process.key
                && view.visible
                && view.dpi == root.dpi
                && visible_height(root.rect, target.rect, view.rect, root.dpi, layout.limits)
                    .is_some()
            {
                return ConfirmedAd;
            }
        }
        SuspectedAd
    }
}
