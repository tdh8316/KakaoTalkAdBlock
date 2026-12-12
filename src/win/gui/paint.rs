//! Render the fixed-size settings panel in logical pixels. Buttons remain
//! native child windows for keyboard navigation and accessibility.
use std::{cell::Cell, ptr};
use windows::{
    Win32::{
        Foundation::{COLORREF, E_FAIL, HWND, RECT},
        Graphics::{Gdi::*, GdiPlus as gp},
        UI::{
            Controls::{DRAWITEMSTRUCT, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED},
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::{GetClientRect, GetDlgItem, SetWindowTextW},
        },
    },
    core::{Error, HSTRING, Result, w},
};

use super::{CONTROLS, DIAGNOSE, FILTER, LOGIN, Status, px};

const BG: u32 = 0xF5F6F8;
const INK: u32 = 0x20232C;
const GOLD: u32 = 0xFFD344;
const WHITE: u32 = 0xFFFFFF;
const LINE: u32 = 0xE3E6EC;
const NOTICE: &str = "카카오톡의 전자서명을 확인했습니다.";

pub(super) struct Runtime(usize);

impl Runtime {
    pub(super) fn start() -> Result<Self> {
        let mut token = 0;
        let input = gp::GdiplusStartupInput {
            GdiplusVersion: 1,
            SuppressExternalCodecs: true.into(),
            ..Default::default()
        };
        // SAFETY: GDI+ receives initialized version 1 parameters and a live output token.
        if unsafe { gp::GdiplusStartup(&mut token, &input, ptr::null_mut()) } != gp::Ok {
            return Err(Error::new(E_FAIL, "그래픽 구성 요소를 시작할 수 없습니다."));
        }
        Ok(Self(token))
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: This token covers the lifetime of all window drawing operations.
        unsafe { gp::GdiplusShutdown(self.0) };
    }
}

#[derive(Clone, Copy)]
pub(super) struct View {
    pub title: &'static str,
    pub scanning: bool,
    pub notice: bool,
    dot: u32,
    enabled: bool,
    applied: bool,
    startup: bool,
}

impl View {
    pub fn new(status: &Status, enabled: bool, startup: bool) -> Self {
        let (title, dot) = match status {
            Status::Disabled => ("광고 차단 꺼짐", 0xA7AEBC),
            Status::Paused => ("목록 창 대기 중", GOLD),
            Status::Waiting => ("카카오톡 대기 중", GOLD),
            Status::Checking => ("실행 파일 확인 중", GOLD),
            Status::Watching => ("광고 대기 중", GOLD),
            Status::Unconfirmed => ("화면 판정 보류", 0xFFAA74),
            Status::Applied => ("광고 차단 중", 0x68DFAC),
            Status::Restoring => ("화면 복원 중", GOLD),
            Status::Unsupported => ("지원 여부 미확인", 0xFFAA74),
            Status::Error(_) => ("차단 중단", 0xFF867E),
        };
        Self {
            title,
            scanning: false,
            notice: false,
            dot,
            enabled,
            applied: matches!(status, Status::Applied),
            startup,
        }
    }
}

thread_local! {
    static VIEW: Cell<View> = Cell::new(View::new(&Status::Disabled, false, false));
}

pub(super) fn update(hwnd: HWND, view: View) {
    VIEW.set(view);
    // SAFETY: Preserve native button names including the current state for
    // assistive technology. Each handle belongs to the live settings panel.
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
        for (id, label, _) in &CONTROLS {
            if let Ok(child) = GetDlgItem(Some(hwnd), *id as i32) {
                if *id == DIAGNOSE {
                    let label = if view.scanning { "진단 중" } else { *label };
                    let _ = SetWindowTextW(child, &HSTRING::from(label));
                    let _ = InvalidateRect(Some(child), None, false);
                    continue;
                }
                if *id != FILTER && *id != LOGIN {
                    continue;
                }
                let on = if *id == FILTER {
                    view.enabled
                } else {
                    view.startup
                };
                let mut name = format!("{label}, {}", if on { "켜짐" } else { "꺼짐" });
                if *id == FILTER {
                    name.push_str(&format!(", {}", view.title));
                    if view.notice {
                        name.push_str(&format!(", {NOTICE}"));
                    }
                }
                let _ = SetWindowTextW(child, &HSTRING::from(name));
                let _ = InvalidateRect(Some(child), None, false);
            }
        }
    }
}

struct Art {
    graphics: *mut gp::GpGraphics,
    brush: *mut gp::GpSolidFill,
    dpi: u32,
}

impl Art {
    fn new(dc: HDC, dpi: u32, background: u32) -> Option<Self> {
        let mut art = Self {
            graphics: ptr::null_mut(),
            brush: ptr::null_mut(),
            dpi,
        };
        // SAFETY: Drawing is synchronous on a compatible memory DC. GDI+
        // resources are destroyed before GDI text drawing or the final blit.
        unsafe {
            if gp::GdipCreateFromHDC(dc, &mut art.graphics) != gp::Ok
                || gp::GdipCreateSolidFill(0xFF000000, &mut art.brush) != gp::Ok
            {
                return None;
            }
            let _ = gp::GdipSetSmoothingMode(art.graphics, gp::SmoothingModeAntiAlias);
            let _ = gp::GdipGraphicsClear(art.graphics, background | 0xFF000000);
        }
        Some(art)
    }

    fn color(&self, rgb: u32) -> *mut gp::GpBrush {
        // SAFETY: The brush belongs to this canvas and is used sequentially.
        unsafe {
            let _ = gp::GdipSetSolidFillColor(self.brush, rgb | 0xFF000000);
        }
        self.brush.cast()
    }

    fn box_at(&self, [x, y, width, height]: [i32; 4], radius: i32, color: u32) {
        let [x, y, right, bottom] = [x, y, x + width, y + height].map(|v| px(v, self.dpi));
        let d = px(2 * radius, self.dpi).min(right - x).min(bottom - y);
        let brush = self.color(color);
        // SAFETY: A local path is created and destroyed here. No path or brush
        // is used after the owning canvas is released.
        unsafe {
            if d == 0 {
                let _ = gp::GdipFillRectangleI(self.graphics, brush, x, y, right - x, bottom - y);
            } else if 2 * radius == height && width == height {
                let _ = gp::GdipFillEllipseI(self.graphics, brush, x, y, right - x, bottom - y);
            } else {
                let mut path = ptr::null_mut();
                if gp::GdipCreatePath(gp::FillModeAlternate, &mut path) != gp::Ok {
                    return;
                }
                for (a, b, angle) in [
                    (x, y, 180.),
                    (right - d, y, 270.),
                    (right - d, bottom - d, 0.),
                    (x, bottom - d, 90.),
                ] {
                    let _ = gp::GdipAddPathArcI(path, a, b, d, d, angle, 90.);
                }
                let _ = gp::GdipClosePathFigure(path);
                let _ = gp::GdipFillPath(self.graphics, brush, path);
                let _ = gp::GdipDeletePath(path);
            }
        }
    }

    fn polygon(&self, points: &[(i32, i32)], color: u32) {
        let points: Vec<_> = points
            .iter()
            .map(|&(x, y)| gp::Point {
                X: px(x, self.dpi),
                Y: px(y, self.dpi),
            })
            .collect();
        // SAFETY: The vector owns all points until the synchronous fill completes.
        unsafe {
            let _ = gp::GdipFillPolygonI(
                self.graphics,
                self.color(color),
                points.as_ptr(),
                points.len() as i32,
                gp::FillModeAlternate,
            );
        }
    }

    fn shield(&self, active: bool) {
        self.box_at([309, 28, 106, 106], 53, 0x2C303A);
        self.box_at([318, 37, 88, 88], 44, 0x373B45);
        self.polygon(
            &[
                (362, 46),
                (391, 56),
                (390, 79),
                (387, 91),
                (381, 101),
                (372, 109),
                (362, 115),
                (352, 109),
                (343, 101),
                (337, 91),
                (334, 79),
                (333, 56),
            ],
            GOLD,
        );
        self.polygon(
            &[
                (362, 46),
                (391, 56),
                (390, 79),
                (387, 91),
                (381, 101),
                (372, 109),
                (362, 115),
            ],
            0xF5B92E,
        );
        if active {
            self.polygon(
                &[
                    (344, 78),
                    (349, 73),
                    (358, 82),
                    (375, 64),
                    (380, 69),
                    (358, 92),
                ],
                INK,
            );
        } else {
            self.box_at([350, 75, 24, 6], 3, INK);
        }
        for (x, y) in [(320, 48), (401, 101)] {
            self.polygon(
                &[
                    (x, y - 6),
                    (x + 2, y - 2),
                    (x + 6, y),
                    (x + 2, y + 2),
                    (x, y + 6),
                    (x - 2, y + 2),
                    (x - 6, y),
                    (x - 2, y - 2),
                ],
                GOLD,
            );
        }
    }
}

impl Drop for Art {
    fn drop(&mut self) {
        // SAFETY: Both pointers are either null or unique GDI+ objects.
        unsafe {
            if !self.brush.is_null() {
                let _ = gp::GdipDeleteBrush(self.brush.cast());
            }
            if !self.graphics.is_null() {
                let _ = gp::GdipDeleteGraphics(self.graphics);
            }
        }
    }
}

struct Canvas {
    dc: HDC,
    dpi: u32,
}

impl Canvas {
    fn label(&self, text: &str, rect: [i32; 4], size: i32, bold: bool, rgb: u32, center: bool) {
        let [left, top, right, bottom] = rect.map(|v| px(v, self.dpi));
        let mut r = RECT {
            left,
            top,
            right,
            bottom,
        };
        let mut units: Vec<u16> = text.encode_utf16().collect();
        let align = if center { DT_CENTER } else { DT_LEFT };
        // SAFETY: Restore the previous font before releasing the new one.
        // DrawTextW receives an exact UTF-16 slice and a writable rectangle.
        unsafe {
            let font = CreateFontW(
                -px(size, self.dpi),
                0,
                0,
                0,
                if bold { 700 } else { 400 },
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Malgun Gothic"),
            );
            let old = SelectObject(self.dc, font.into());
            SetBkMode(self.dc, TRANSPARENT);
            SetTextColor(self.dc, COLORREF(rgb.swap_bytes() >> 8));
            DrawTextW(
                self.dc,
                &mut units,
                &mut r,
                align | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            SelectObject(self.dc, old);
            let _ = DeleteObject(font.into());
        }
    }
}

fn buffered(hwnd: HWND, target: HDC, rect: RECT, draw: impl FnOnce(Canvas)) {
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return;
    }
    // SAFETY: The compatible bitmap and DC are local to this paint operation.
    // The bitmap is unselected before deletion. The target belongs to Windows.
    unsafe {
        let dc = CreateCompatibleDC(Some(target));
        if dc.is_invalid() {
            return;
        }
        let bmp = CreateCompatibleBitmap(target, width, height);
        if !bmp.is_invalid() {
            let old = SelectObject(dc, bmp.into());
            draw(Canvas {
                dc,
                dpi: GetDpiForWindow(hwnd).max(96),
            });
            let _ = BitBlt(
                target,
                rect.left,
                rect.top,
                width,
                height,
                Some(dc),
                0,
                0,
                SRCCOPY,
            );
            SelectObject(dc, old);
            let _ = DeleteObject(bmp.into());
        }
        let _ = DeleteDC(dc);
    }
}

pub(super) fn window(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let mut rect = RECT::default();
    // SAFETY: The window procedure calls this for WM_PAINT; pair Begin/EndPaint.
    unsafe {
        let dc = BeginPaint(hwnd, &mut ps);
        if GetClientRect(hwnd, &mut rect).is_ok() {
            buffered(hwnd, dc, rect, |c| {
                let v = VIEW.get();
                let offset = if v.notice { 14 } else { 0 };
                if let Some(a) = Art::new(c.dc, c.dpi, BG) {
                    a.box_at([20, 18, 404, 124], 16, INK);
                    a.box_at([42, 75 - offset, 10, 10], 5, v.dot);
                    a.shield(v.applied);
                    a.box_at([20, 158, 404, 120], 14, LINE);
                    a.box_at([21, 159, 402, 118], 13, WHITE);
                    a.box_at([40, 217, 364, 1], 0, LINE);
                }
                c.label(
                    v.title,
                    [64, 60 - offset, 308, 100 - offset],
                    25,
                    true,
                    WHITE,
                    false,
                );
                if v.notice {
                    c.label(NOTICE, [42, 89, 309, 119], 13, false, GOLD, false);
                }
                for (id, label, [x, y, _, height]) in CONTROLS {
                    if matches!(id, FILTER | LOGIN) {
                        c.label(label, [40, y, x - 15, y + height], 15, true, INK, false);
                    }
                }
            });
        }
        let _ = EndPaint(hwnd, &ps);
    }
}

pub(super) fn button(hwnd: HWND, item: &DRAWITEMSTRUCT) {
    let id = item.CtlID as usize;
    let Some(&(_, label, [_, _, width, height])) = CONTROLS.iter().find(|c| c.0 == id) else {
        return;
    };
    let focused = item.itemState.0 & ODS_FOCUS.0 != 0 && item.itemState.0 & ODS_NOFOCUSRECT.0 == 0;
    let pressed = item.itemState.0 & ODS_SELECTED.0 != 0;
    let switch = matches!(id, FILTER | LOGIN);
    let v = VIEW.get();
    buffered(hwnd, item.hDC, item.rcItem, |c| {
        if let Some(a) = Art::new(c.dc, c.dpi, if switch { WHITE } else { BG }) {
            if switch {
                let on = if id == FILTER { v.enabled } else { v.startup };
                let track = match (on, pressed) {
                    (true, false) => GOLD,
                    (true, true) => 0xE6B32A,
                    (false, false) => 0xC3C8D2,
                    (false, true) => 0xA5ADBB,
                };
                let edge = if focused { 2 } else { 0 };
                if focused {
                    a.box_at([0, 0, width, height], height / 2, 0xAD7A00);
                }
                a.box_at(
                    [edge, edge, width - 2 * edge, height - 2 * edge],
                    height / 2 - edge,
                    track,
                );
                let knob = height - 6;
                a.box_at(
                    [if on { width - knob - 3 } else { 3 }, 3, knob, knob],
                    knob / 2,
                    if on { INK } else { WHITE },
                );
            } else {
                a.box_at(
                    [0, 0, width, height],
                    10,
                    if focused { 0x9D7200 } else { 0xD9DDE5 },
                );
                let edge = if focused { 2 } else { 1 };
                a.box_at(
                    [edge, edge, width - 2 * edge, height - 2 * edge],
                    10 - edge,
                    if pressed { LINE } else { WHITE },
                );
            }
        }
        if !switch {
            let label = if v.scanning && id == DIAGNOSE {
                "진단 중"
            } else {
                label
            };
            c.label(label, [0, 0, width, height], 14, true, INK, true);
        }
    });
}
