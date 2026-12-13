//! Observation hints and independently validated layouts have separate lifecycles.

use super::discovery::Image;
use super::geometry::BottomBand;

pub(super) mod eva;
#[cfg(windows)]
pub(crate) use eva::aligned_bottom;

pub const RULE_VERSION: u32 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Eva,
    Qt6,
    Chromium,
    Other,
}

impl Class {
    pub fn identify(name: &str) -> Self {
        match name {
            "EVA_Window" | "EVA_Window_Dblclk" | "EVA_ChildWindow" => Self::Eva,
            "Chrome_WidgetWin_0" | "Chrome_WidgetWin_1" | "Chrome Legacy Window" => Self::Chromium,
            s if s.starts_with("Qt6") && s.ends_with("QWindowIcon") => Self::Qt6,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleHint {
    Unknown,
    Other,
    Moment,
    AdFit,
    OnlineMainView,
    LockModeView,
}

impl TitleHint {
    /// Compare only fixed tokens. Do not allocate or return the original string.
    pub fn from_utf16(value: &[u16]) -> Self {
        if value.is_empty() {
            return Self::Unknown;
        }
        for (text, hint) in [
            ("MOMENT 광고", Self::Moment),
            ("AdFit NAS Advertisement", Self::AdFit),
            ("OnlineMainView", Self::OnlineMainView),
            ("LockModeView", Self::LockModeView),
        ] {
            if value.iter().copied().eq(text.encode_utf16()) {
                return hint;
            }
        }
        Self::Other
    }

    pub fn is_ad_hint(self) -> bool {
        matches!(self, Self::Moment | Self::AdFit)
    }
}

/// A reviewed layout binds a build to one exact child path and content boundary.
/// Keep empty until observation and normal-function regression tests are recorded.
pub(super) const VERIFIED: &[Layout] = &[];

pub(super) struct Layout {
    pub image: Image,
    pub version: [u16; 4],
    /// Exact classes from the top-level window down to the candidate.
    pub classes: &'static [&'static str],
    pub title: TitleHint,
    /// One direct child of the root must match both content signals.
    pub content_class: &'static str,
    pub content_title: TitleHint,
    pub limits: BottomBand,
}
