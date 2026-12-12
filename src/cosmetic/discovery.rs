//! A single scan, with no raw window captions or executable paths.

use super::geometry::Rect;
use super::profiles::TitleHint;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProcessKey {
    pub pid: u32,
    /// Creation FILETIME in 100 ns ticks. A PID can be recycled.
    pub created: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Image {
    KakaoTalk,
    KakaoTalkUi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessInfo {
    pub key: ProcessKey,
    pub image: Image,
    pub version: Option<[u16; 4]>,
    /// Diagnostic only. A matching path does not establish publisher identity.
    pub standard_path: bool,
}

#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImageCheck {
    Signed([u16; 4]),
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    TopLevel { owner: Option<WindowId> },
    Child { parent: WindowId },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowSnapshot {
    pub id: WindowId,
    pub process: ProcessKey,
    pub relation: Relation,
    pub class: String,
    pub title: TitleHint,
    pub rect: Rect,
    pub dpi: u32,
    /// Effective visibility includes the chain of parent windows.
    pub visible: bool,
    /// A child may request display even if a hidden ancestor masks it.
    pub style_visible: bool,
}

#[derive(Debug, Default)]
pub struct Observation {
    pub processes: Vec<ProcessInfo>,
    pub windows: Vec<WindowSnapshot>,
    pub skipped_processes: usize,
    pub skipped_windows: usize,
    #[cfg(windows)]
    pub(crate) checked_images: Vec<(ProcessInfo, ImageCheck)>,
    #[cfg(windows)]
    pub(crate) marked: bool,
}

#[cfg(windows)]
impl Observation {
    pub(crate) fn image_check(&self, process: ProcessInfo) -> ImageCheck {
        self.checked_images
            .iter()
            .find(|(info, _)| *info == process)
            .map_or(ImageCheck::Rejected, |(_, check)| *check)
    }

    pub fn image_checked(&self, process: ProcessInfo) -> bool {
        self.image_check(process) != ImageCheck::Rejected
    }

    pub fn detector(&self, process: ProcessInfo) -> super::detector::Detector<'_> {
        use super::detector::Detector;
        if self.image_checked(process) && self.skipped_windows == 0 {
            Detector::for_checked_image(process, &self.windows)
        } else {
            Detector::new(process, &self.windows)
        }
    }
}
