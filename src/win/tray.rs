//! Notification area UI. The caller retains ownership of the window and icon.
use std::mem::size_of;

use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, HWND, LPARAM, POINT, WPARAM},
        UI::{
            Shell::{
                NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIIF_NOSOUND,
                NIIF_RESPECT_QUIET_TIME, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETFOCUS,
                NIM_SETVERSION, NIN_BALLOONUSERCLICK, NIN_SELECT, NINF_KEY, NOTIFYICON_VERSION_4,
                NOTIFYICONDATAW, NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect, Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AppendMenuW, CreatePopupMenu, GetCursorPos, HICON, MF_CHECKED, MF_GRAYED,
                MF_SEPARATOR, MF_STRING, MF_UNCHECKED, PostMessageW, SetForegroundWindow,
                SetMenuDefaultItem, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_WORKAREA,
                TrackPopupMenu, WM_APP, WM_CONTEXTMENU, WM_LBUTTONUP, WM_NULL,
            },
        },
    },
    core::{Error, HSTRING, Owned, PCWSTR, Result, w},
};

pub(super) const CALLBACK: u32 = WM_APP + 10;
const ICON_ID: u32 = 1;
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
const PRODUCT: &str = "KakaoTalk AdBlock";
const NOTICE_TITLE: &str = "카카오톡 호환성 안내";
const NOTICE_BODY: &str =
    "카카오톡의 전자서명을 확인했습니다. 창 구조상 하단 광고를 구분할 수 있을 때만 차단합니다.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    Open = 1,
    Toggle,
    Startup,
    Exit,
    Diagnose,
    Help,
}

pub(super) struct Tray {
    data: NOTIFYICONDATAW,
    registered: bool,
}

fn identity(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        ..Default::default()
    }
}

fn shell_text<const N: usize>(chars: impl Iterator<Item = char>) -> [u16; N] {
    let mut text = [0; N];
    let mut end = 0;
    for ch in chars {
        let next = end + ch.len_utf16();
        if ch == '\0' || next >= text.len() {
            break;
        }
        ch.encode_utf16(&mut text[end..next]);
        end = next;
    }
    text
}

fn tooltip(status: &str) -> [u16; 128] {
    let separator = if status.is_empty() { "" } else { "\n" };
    shell_text(
        PRODUCT
            .chars()
            .chain(separator.chars())
            .chain(status.chars()),
    )
}

fn compatibility_notice(hwnd: HWND) -> NOTIFYICONDATAW {
    // Keep the detected version out of Windows notification history.
    NOTIFYICONDATAW {
        uFlags: NIF_INFO,
        szInfoTitle: shell_text(NOTICE_TITLE.chars()),
        szInfo: shell_text(NOTICE_BODY.chars()),
        dwInfoFlags: NIIF_INFO | NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME,
        ..identity(hwnd)
    }
}

impl Tray {
    pub(super) fn new(hwnd: HWND, icon: HICON) -> Result<Self> {
        if hwnd.0.is_null() || icon.0.is_null() {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let mut tray = Self {
            data: NOTIFYICONDATAW {
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
                uCallbackMessage: CALLBACK,
                hIcon: icon,
                szTip: tooltip(""),
                ..identity(hwnd)
            },
            registered: false,
        };
        tray.recreate()?;
        Ok(tray)
    }

    pub(super) fn recreate(&mut self) -> Result<()> {
        // Explorer discards both the icon and the negotiated callback version.
        // SAFETY: The owner retains the HWND and HICON throughout this registration.
        if !unsafe { Shell_NotifyIconW(NIM_ADD, &self.data) }.as_bool() {
            return Err(Error::new(E_FAIL, "트레이 아이콘을 등록하지 못했습니다."));
        }
        self.registered = true;
        let mut version = identity(self.data.hWnd);
        version.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: The version union and identity refer to the icon just registered.
        if !unsafe { Shell_NotifyIconW(NIM_SETVERSION, &version) }.as_bool() {
            self.remove();
            return Err(Error::new(
                E_FAIL,
                "트레이 아이콘의 입력 방식을 설정하지 못했습니다.",
            ));
        }
        Ok(())
    }

    pub(super) fn update(&mut self, status: &str) -> Result<()> {
        self.data.szTip = tooltip(status);
        let change = NOTIFYICONDATAW {
            uFlags: NIF_TIP | NIF_SHOWTIP,
            szTip: self.data.szTip,
            ..identity(self.data.hWnd)
        };
        // SAFETY: The tooltip is NUL-terminated and copied during the call.
        if !unsafe { Shell_NotifyIconW(NIM_MODIFY, &change) }.as_bool() {
            return Err(Error::new(E_FAIL, "트레이 상태를 갱신하지 못했습니다."));
        }
        Ok(())
    }

    pub(super) fn notify_compatibility(&self) -> bool {
        // Don't store NIF_INFO on the icon. Explorer recreation and tooltip
        // changes must never replay an old notification.
        let notice = compatibility_notice(self.data.hWnd);
        // SAFETY: The shell copies both terminated buffers during this call.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &notice) }.as_bool()
    }

    fn remove(&mut self) {
        if self.registered {
            // SAFETY: Only delete this window's icon. The HICON is still caller-owned.
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &identity(self.data.hWnd)) };
            self.registered = false;
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
    }
}

pub(super) fn action(
    hwnd: HWND,
    _wparam: WPARAM,
    lparam: LPARAM,
    enabled: bool,
    startup: bool,
    status: &str,
) -> Option<Command> {
    let packed = lparam.0 as u32;
    if packed >> 16 != ICON_ID {
        return None;
    }
    match packed & 0xffff {
        WM_LBUTTONUP | NIN_SELECT | NIN_KEYSELECT | NIN_BALLOONUSERCLICK => Some(Command::Open),
        WM_CONTEXTMENU => show_menu(hwnd, enabled, startup, status).ok().flatten(),
        _ => None,
    }
}

fn menu_anchor(hwnd: HWND) -> Result<POINT> {
    // WM_CONTEXTMENU does not guarantee valid anchor coordinates in WPARAM.
    // The shell rectangle already uses screen coordinates, including negative
    // positions on secondary monitors. Avoid a fixed DPI-dependent offset.
    let icon = NOTIFYICONIDENTIFIER {
        cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        ..Default::default()
    };
    // SAFETY: The initialized icon identifier is valid for this query.
    if let Ok(rect) = unsafe { Shell_NotifyIconGetRect(&icon) } {
        return Ok(POINT {
            x: rect.left,
            y: rect.top,
        });
    }
    let mut point = POINT::default();
    // SAFETY: The output point is writable and valid until return.
    unsafe { GetCursorPos(&mut point)? };
    Ok(point)
}

fn show_menu(hwnd: HWND, enabled: bool, startup: bool, status: &str) -> Result<Option<Command>> {
    let point = menu_anchor(hwnd)?;
    let check = |active| if active { MF_CHECKED } else { MF_UNCHECKED };
    let label = HSTRING::from(status.replace('&', "&&").replace(char::is_control, " "));
    // SAFETY: Only this scope owns the new popup. AppendMenuW copies the strings,
    // and Owned destroys the menu on all paths after tracking is complete.
    let selected = unsafe {
        let menu = Owned::new(CreatePopupMenu()?);
        if !status.is_empty() {
            AppendMenuW(*menu, MF_GRAYED | MF_STRING, 0, &label)?;
        }
        AppendMenuW(*menu, MF_STRING, Command::Open as usize, w!("창 열기(&O)"))?;
        SetMenuDefaultItem(*menu, Command::Open as u32, 0)?;
        AppendMenuW(*menu, MF_SEPARATOR, 0, PCWSTR::null())?;
        AppendMenuW(
            *menu,
            MF_STRING | check(enabled),
            Command::Toggle as usize,
            w!("하단 광고 차단(&B)"),
        )?;
        AppendMenuW(
            *menu,
            MF_STRING | check(startup),
            Command::Startup as usize,
            w!("로그인 시 자동 실행(&S)"),
        )?;
        AppendMenuW(*menu, MF_SEPARATOR, 0, PCWSTR::null())?;
        AppendMenuW(*menu, MF_STRING, Command::Diagnose as usize, w!("진단(&D)"))?;
        AppendMenuW(
            *menu,
            MF_STRING,
            Command::Help as usize,
            w!("복구 안내(&H)"),
        )?;
        AppendMenuW(*menu, MF_SEPARATOR, 0, PCWSTR::null())?;
        AppendMenuW(
            *menu,
            MF_STRING,
            Command::Exit as usize,
            w!("복원 후 종료(&X)"),
        )?;
        // TrackPopupMenu runs a nested message loop. Return the selected ID
        // directly, without also dispatching WM_COMMAND to the owner.
        let _ = SetForegroundWindow(hwnd);
        let choice = TrackPopupMenu(
            *menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY | TPM_WORKAREA,
            point.x,
            point.y,
            None,
            hwnd,
            None,
        )
        .0;
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        if choice == 0 {
            let _ = Shell_NotifyIconW(NIM_SETFOCUS, &identity(hwnd));
        }
        choice
    };
    Ok([
        Command::Open,
        Command::Toggle,
        Command::Startup,
        Command::Exit,
        Command::Diagnose,
        Command::Help,
    ]
    .into_iter()
    .find(|command| *command as i32 == selected))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notice_only_changes_info_and_preserves_the_shells_quiet_settings() {
        let notice = compatibility_notice(HWND::default());
        assert_eq!(notice.uID, ICON_ID);
        assert_eq!(notice.uFlags, NIF_INFO);
        assert_eq!(
            notice.dwInfoFlags,
            NIIF_INFO | NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME
        );
        for (field, expected) in [
            (&notice.szInfoTitle[..], NOTICE_TITLE),
            (&notice.szInfo[..], NOTICE_BODY),
        ] {
            let end = field.iter().position(|&unit| unit == 0).unwrap();
            assert_eq!(String::from_utf16(&field[..end]).unwrap(), expected);
        }
        assert_eq!(shell_text::<3>("a🚀".chars()), [97, 0, 0]);
    }

    #[test]
    fn tooltip_terminates_without_splitting_utf16_pairs() {
        let prefix = format!("{PRODUCT}\n");
        let room = 127 - prefix.encode_utf16().count();
        for spare in [0, 1, 2] {
            let status = format!("{}🚀more", "가".repeat(room - spare));
            let text = tooltip(&status);
            let len = text.iter().position(|&c| c == 0).unwrap();
            let decoded = String::from_utf16(&text[..len]).unwrap();
            assert!(decoded.starts_with(&prefix));
            assert_eq!(decoded.ends_with('🚀'), spare == 2);
        }
        assert_eq!(tooltip("켜짐\0숨김"), tooltip("켜짐"));
    }

    #[test]
    fn handles_keyboard_and_mouse_activation_for_this_icon_only() {
        let click = |id: u32, code: u32| {
            action(
                HWND::default(),
                WPARAM(0),
                LPARAM(((id << 16) | code) as isize),
                false,
                false,
                "",
            )
        };
        for code in [
            NIN_SELECT,
            NIN_KEYSELECT,
            WM_LBUTTONUP,
            NIN_BALLOONUSERCLICK,
        ] {
            assert_eq!(click(ICON_ID, code), Some(Command::Open));
            assert_eq!(click(ICON_ID + 1, code), None);
        }
        assert_eq!(click(ICON_ID, WM_NULL), None);
        assert_eq!(click(ICON_ID + 1, WM_CONTEXTMENU), None);
    }
}
