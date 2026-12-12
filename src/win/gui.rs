//! Native settings window. The message loop owns all mutable state. WndProc
//! posts commands rather than borrowing that state across reentrant Win32 calls.
mod paint;

use super::{
    cosmetic::{Controller, Status},
    settings,
    tray::{self, Command, Tray},
    window::ThreadDpi,
};
use std::{
    process::ExitCode,
    sync::atomic::{AtomicU32, Ordering},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{InvalidateRect, UpdateWindow},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem, GetDpiForWindow},
            Input::KeyboardAndMouse::{GetFocus, SetFocus, VK_ESCAPE, VK_RETURN},
            WindowsAndMessaging::*,
        },
    },
    core::{Error, HSTRING, PCWSTR, Result, w},
};

const TITLE: PCWSTR = w!("KakaoTalk AdBlock");
const CLASS: PCWSTR = w!("KakaoTalkAdBlock.Settings.v1");
const SHOW: u32 = WM_APP + 20;
const CLICK: u32 = WM_APP + 21;
const MENU: u32 = WM_APP + 22;
const RECREATE: u32 = WM_APP + 23;
const FILTER: usize = 101;
const LOGIN: usize = 102;
const EXIT: usize = 103;
const HIDE: usize = 104;
const DIAGNOSE: usize = 105;
const HELP: usize = 106;
const WIDTH: i32 = 444;
const HEIGHT: i32 = 358;
const STYLE: WINDOW_STYLE =
    WINDOW_STYLE(WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_CLIPCHILDREN.0);
// Each native button occupies just its painted bounds. The parent draws
// the two non-interactive labels and the space between them and the switches.
const CONTROLS: [(usize, &str, [i32; 4]); 5] = [
    (FILTER, "하단 광고 차단", [358, 179, 46, 24]),
    (LOGIN, "로그인 시 자동 실행", [358, 233, 46, 24]),
    (DIAGNOSE, "진단", [20, 294, 124, 44]),
    (HELP, "복구 안내", [152, 294, 124, 44]),
    (EXIT, "복원 후 종료", [284, 294, 140, 44]),
];
static TASKBAR: AtomicU32 = AtomicU32::new(0);

pub fn run(hidden: bool) -> ExitCode {
    if let Err(e) = launch(hidden) {
        alert(None, &format!("설정 창을 시작하지 못했습니다.\n{e}"));
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn alert(parent: Option<HWND>, text: &str) {
    // SAFETY: Both strings outlive the modal call. No Rust borrow enters WndProc.
    unsafe {
        MessageBoxW(parent, &HSTRING::from(text), TITLE, MB_OK | MB_ICONWARNING);
    }
}

const HELP_TEXT: &str = "1. 카카오톡 메인 창을 열고 ‘하단 광고 차단’을 끄세요.

2. 화면이 복원되지 않으면 ‘복원 후 종료’를 누르세요.
    광고 차단 프로그램만 종료됩니다.

3. 문제가 계속되면 시스템 트레이에서 카카오톡을
    완전히 종료한 뒤 직접 다시 실행하세요.";

fn information(hwnd: HWND, title: PCWSTR, text: &str) {
    // SAFETY: The parent and both strings are live for the modal call.
    unsafe {
        MessageBoxW(
            Some(hwnd),
            &HSTRING::from(text),
            title,
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

fn diagnose(active_status: Option<&str>) -> std::result::Result<String, &'static str> {
    let scan = super::observe().map_err(|_| "카카오톡 창을 조회할 수 없습니다.")?;
    Ok(crate::diagnostics::session_summary(&scan, active_status))
}

fn launch(hidden: bool) -> Result<()> {
    let _dpi = ThreadDpi::physical_pixels()?;
    let Some(instance) = super::instance::gui()? else {
        if !hidden {
            // A second launch can arrive while the first one initializes GDI+.
            for _ in 0..20 {
                // SAFETY: Search by this application's fixed class and caption.
                if let Ok(other) = unsafe { FindWindowW(CLASS, TITLE) } {
                    // SAFETY: Ask the other instance to reveal its settings.
                    unsafe {
                        PostMessageW(Some(other), SHOW, WPARAM(0), LPARAM(0))?;
                    }
                    return Ok(());
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            return Err(Error::new(
                windows::Win32::Foundation::E_FAIL,
                "기존 설정 창이 아직 열리지 않았습니다.",
            ));
        }
        return Ok(());
    };
    let _graphics = paint::Runtime::start()?;
    let (hwnd, icon) = create_window()?;
    let mut app = App::new(hwnd, icon, hidden);
    let result = app.pump();
    if let Err(e) = app.controller.shutdown() {
        alert(Some(hwnd), &e);
    }
    drop(app);
    // SAFETY: Menu/icon and worker are gone. Only our own UI thread destroys this window.
    unsafe { DestroyWindow(hwnd)? };
    drop(instance);
    result
}

fn px(value: i32, dpi: u32) -> i32 {
    (value * dpi as i32 + 48) / 96
}

fn size(dpi: u32) -> Result<(i32, i32)> {
    let mut r = RECT {
        right: px(WIDTH, dpi),
        bottom: px(HEIGHT, dpi),
        ..Default::default()
    };
    // SAFETY: Rect is writable and matches the style used for CreateWindowExW.
    unsafe {
        AdjustWindowRectExForDpi(&mut r, STYLE, false, WINDOW_EX_STYLE(0), dpi)?;
    }
    Ok((r.right - r.left, r.bottom - r.top))
}

fn create_window() -> Result<(HWND, HICON)> {
    // SAFETY: The WNDPROC and class strings are static. The icon is shared
    // with the executable module and the cursor belongs to the system.
    unsafe {
        let module = HINSTANCE(GetModuleHandleW(None)?.0);
        let icon = LoadIconW(Some(module), PCWSTR(1usize as _))?;
        let class = WNDCLASSW {
            hInstance: module,
            lpszClassName: CLASS,
            hIcon: icon,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpfnWndProc: Some(procedure),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(Error::from_thread());
        }
        TASKBAR.store(
            RegisterWindowMessageW(w!("TaskbarCreated")),
            Ordering::Release,
        );
        let (width, height) = size(GetDpiForSystem())?;
        let mut work = RECT::default();
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&raw mut work).cast()),
            Default::default(),
        )?;
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            TITLE,
            STYLE,
            work.left + ((work.right - work.left - width) / 2).max(0),
            work.top + ((work.bottom - work.top - height) / 2).max(0),
            width,
            height,
            None,
            None,
            Some(module),
            None,
        )?;
        create_controls(hwnd, module)?;
        position_controls(hwnd, GetDpiForWindow(hwnd))?;
        if SetTimer(Some(hwnd), 1, 350, None) == 0 {
            return Err(Error::from_thread());
        }
        Ok((hwnd, icon))
    }
}

fn create_controls(hwnd: HWND, module: HINSTANCE) -> Result<()> {
    for (id, label, _) in CONTROLS {
        // SAFETY: The live parent owns its children. Each ID is unique and
        // each label stays valid until the creation call returns.
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("BUTTON"),
                &HSTRING::from(label),
                WS_VISIBLE | WS_CHILD | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                0,
                0,
                1,
                1,
                Some(hwnd),
                Some(HMENU(id as _)),
                Some(module),
                None,
            )?;
        }
    }
    Ok(())
}

fn position_controls(hwnd: HWND, dpi: u32) -> Result<()> {
    for (id, _, [x, y, w, h]) in CONTROLS {
        // SAFETY: Each ID belongs to a child of this window. Round the size
        // in the button's local coordinates, just as the painter does.
        unsafe {
            let control = GetDlgItem(Some(hwnd), id as i32)?;
            MoveWindow(
                control,
                px(x, dpi),
                px(y, dpi),
                px(w, dpi),
                px(h, dpi),
                true,
            )?;
        }
    }
    Ok(())
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    std::panic::catch_unwind(|| dispatch(hwnd, msg, wp, lp)).unwrap_or_else(|_| {
        // SAFETY: End the UI loop to let the controller restore on a callback panic.
        unsafe { PostQuitMessage(1) };
        LRESULT(0)
    })
}

fn dispatch(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: Messages originate from our window procedure. Only use typed
    // pointers in their matching system message and never retain them.
    unsafe {
        let post = |kind, param| {
            let _ = PostMessageW(Some(hwnd), kind, param, lp);
        };
        match msg {
            WM_PAINT => paint::window(hwnd),
            WM_ERASEBKGND => return LRESULT(1),
            WM_DRAWITEM if lp.0 != 0 => {
                paint::button(hwnd, &*(lp.0 as *const _));
                return LRESULT(1);
            }
            WM_DPICHANGED if lp.0 != 0 => {
                let r = &*(lp.0 as *const RECT);
                let dpi = wp.0 as u32 & 0xffff;
                if let Ok((width, height)) = size(dpi) {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        r.left,
                        r.top,
                        width,
                        height,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    let _ = position_controls(hwnd, dpi);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            WM_COMMAND if wp.0 >> 16 == BN_CLICKED as usize => post(CLICK, wp),
            WM_CLOSE => post(CLICK, WPARAM(HIDE)),
            WM_SYSCOMMAND if wp.0 & 0xfff0 == SC_MINIMIZE as usize => post(CLICK, WPARAM(HIDE)),
            WM_ENDSESSION if wp.0 != 0 => PostQuitMessage(0),
            tray::CALLBACK => post(MENU, wp),
            m if m != 0 && m == TASKBAR.load(Ordering::Acquire) => post(RECREATE, wp),
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
    LRESULT(0)
}

struct App {
    hwnd: HWND,
    icon: HICON,
    controller: Controller,
    status: Status,
    enabled: bool,
    startup: bool,
    tray: Option<Tray>,
    retry_tray: Instant,
    notice_until: Option<Instant>,
    retry_notice: Instant,
    diagnostic: Option<JoinHandle<std::result::Result<String, &'static str>>>,
}

impl App {
    fn new(hwnd: HWND, icon: HICON, hidden: bool) -> Self {
        let saved = settings::load();
        let startup = settings::startup();
        let mut app = Self {
            hwnd,
            icon,
            controller: Controller::new(),
            status: Status::Disabled,
            enabled: saved.as_ref().copied().unwrap_or(false),
            startup: startup.as_ref().copied().unwrap_or(false),
            tray: Tray::new(hwnd, icon).ok(),
            retry_tray: Instant::now() + Duration::from_secs(3),
            notice_until: None,
            retry_notice: Instant::now(),
            diagnostic: None,
        };
        if app.enabled {
            app.controller.set_enabled(true);
        }
        app.refresh();
        if !hidden || app.tray.is_none() || saved.is_err() || startup.is_err() {
            app.open();
        }
        for issue in [saved, startup]
            .into_iter()
            .filter_map(std::result::Result::err)
        {
            alert(Some(hwnd), &issue);
        }
        app
    }

    fn open(&self) {
        // SAFETY: The window and its controls are owned by this thread.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            if let Ok(control) = GetDlgItem(Some(self.hwnd), FILTER as i32) {
                let _ = SetFocus(Some(control));
            }
        }
    }

    fn view(&self) -> paint::View {
        let mut view = paint::View::new(&self.status, self.enabled, self.startup);
        view.scanning = self.diagnostic.is_some();
        view.notice = self.notice_until.is_some();
        view
    }

    fn refresh(&mut self) {
        let old_status = self.status.clone();
        self.status = self.controller.status();
        if !self.enabled || !can_notify(&self.status) {
            self.notice_until = None;
        }
        let view = self.view();
        if let Some(tray) = &mut self.tray
            && tray.update(view.title).is_err()
        {
            self.tray = None;
            self.retry_tray = Instant::now() + Duration::from_secs(3);
            self.open();
        }
        paint::update(self.hwnd, view);
        if old_status != self.status
            && let Status::Error(e) = &self.status
        {
            self.open();
            alert(Some(self.hwnd), e);
        }
    }

    fn inline_notice(&mut self, now: Instant) -> bool {
        // SAFETY: Reveal only this process's settings window without activating it.
        unsafe {
            if !IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                if !IsWindowVisible(self.hwnd).as_bool() {
                    return false;
                }
            }
        }
        self.notice_until = Some(now + Duration::from_secs(8));
        paint::update(self.hwnd, self.view());
        // SAFETY: Flush the invalidated region on its owning GUI thread.
        if unsafe { UpdateWindow(self.hwnd) }.as_bool() {
            return true;
        }
        self.notice_until = None;
        paint::update(self.hwnd, self.view());
        false
    }

    fn check_notice(&mut self) {
        let now = Instant::now();
        if self.notice_until.is_some_and(|until| now >= until) {
            self.notice_until = None;
            paint::update(self.hwnd, self.view());
        }
        if !self.enabled || !can_notify(&self.status) || now < self.retry_notice {
            return;
        }
        let Some(version) = self.controller.pending_notice() else {
            return;
        };
        if self.tray.as_ref().is_some_and(Tray::notify_compatibility) || self.inline_notice(now) {
            self.controller.acknowledge_notice(version);
        } else {
            // Don't consume the notice if both display paths were unavailable.
            self.retry_notice = now + Duration::from_secs(3);
        }
    }

    fn recreate_tray(&mut self) {
        // Explorer may have broadcast TaskbarCreated before the shell was ready.
        drop(self.tray.take());
        self.tray = Tray::new(self.hwnd, self.icon).ok();
        self.retry_tray = Instant::now() + Duration::from_secs(3);
        self.refresh();
    }

    fn finish_diagnostic(&mut self) {
        if !self
            .diagnostic
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
        {
            return;
        }
        let Some(job) = self.diagnostic.take() else {
            return;
        };
        self.refresh();
        // A hidden window must not bring up a dialog after the user dismisses it.
        // SAFETY: This is the live settings window on our UI thread.
        if !unsafe { IsWindowVisible(self.hwnd) }.as_bool() {
            return;
        }
        match job.join().unwrap_or(Err("진단 도중 오류가 발생했습니다.")) {
            Ok(report) => information(self.hwnd, w!("진단 결과"), &report),
            Err(e) => alert(Some(self.hwnd), e),
        }
    }

    fn command(&mut self, command: Command) -> bool {
        match command {
            Command::Exit => return false,
            Command::Open => {
                if let Ok(value) = settings::startup() {
                    self.startup = value;
                }
                self.open();
            }
            Command::Diagnose => {
                self.open();
                if self.diagnostic.is_none() {
                    let status = self.controller.status();
                    let active_status =
                        matches!(status, Status::Applied | Status::Paused | Status::Restoring)
                            .then(|| paint::View::new(&status, self.enabled, self.startup).title);
                    match thread::Builder::new()
                        .name("diagnostics".into())
                        .spawn(move || diagnose(active_status))
                    {
                        Ok(job) => self.diagnostic = Some(job),
                        Err(_) => alert(Some(self.hwnd), "진단을 시작하지 못했습니다."),
                    }
                }
            }
            Command::Help => {
                self.open();
                information(self.hwnd, w!("복구 안내"), HELP_TEXT);
            }
            Command::Toggle => {
                let next = !self.enabled;
                let saved = settings::save(next);
                // An OFF request must attempt restoration even on disk failure.
                if !next || saved.is_ok() {
                    self.enabled = next;
                    self.controller.set_enabled(next);
                }
                if let Err(e) = saved {
                    alert(Some(self.hwnd), &e);
                }
            }
            Command::Startup => {
                if let Err(e) = settings::set_startup(!self.startup) {
                    alert(Some(self.hwnd), &e);
                }
                if let Ok(value) = settings::startup() {
                    self.startup = value;
                }
            }
        }
        self.refresh();
        true
    }

    fn pump(&mut self) -> Result<()> {
        loop {
            let mut m = MSG::default();
            // SAFETY: MSG is initialized on each iteration. This thread owns
            // the message queue and all controls used below.
            let read = unsafe { GetMessageW(&mut m, None, 0, 0) }.0;
            if read < 0 {
                return Err(Error::from_thread());
            }
            if read == 0 {
                return Ok(());
            }
            let command = match m.message {
                SHOW => Some(Command::Open),
                CLICK => match m.wParam.0 {
                    FILTER => Some(Command::Toggle),
                    LOGIN => Some(Command::Startup),
                    EXIT => Some(Command::Exit),
                    DIAGNOSE => Some(Command::Diagnose),
                    HELP => Some(Command::Help),
                    HIDE | 2 => {
                        if self.tray.is_none() {
                            alert(
                                Some(self.hwnd),
                                "트레이를 사용할 수 없습니다. ‘복원 후 종료’를 누르세요.",
                            );
                        } else {
                            // SAFETY: Only hide our own settings window when reachable via tray.
                            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
                        }
                        None
                    }
                    _ => None,
                },
                MENU => tray::action(
                    self.hwnd,
                    m.wParam,
                    m.lParam,
                    self.enabled,
                    self.startup,
                    paint::View::new(&self.status, self.enabled, self.startup).title,
                ),
                RECREATE => {
                    self.recreate_tray();
                    if self.tray.is_none() {
                        self.open();
                    }
                    None
                }
                WM_TIMER if m.hwnd == self.hwnd => {
                    if self.tray.is_none() && Instant::now() >= self.retry_tray {
                        self.recreate_tray();
                    }
                    if self.controller.status() != self.status {
                        self.refresh();
                    }
                    self.check_notice();
                    self.finish_diagnostic();
                    None
                }
                WM_KEYDOWN if m.wParam.0 == VK_RETURN.0 as usize => {
                    // SAFETY: Limit the synthetic click to a focused child button.
                    unsafe {
                        let control = GetFocus();
                        if IsChild(self.hwnd, control).as_bool() {
                            SendMessageW(control, BM_CLICK, None, None);
                        }
                    }
                    None
                }
                WM_KEYDOWN if m.wParam.0 == VK_ESCAPE.0 as usize => {
                    // SAFETY: Route Esc through the same path as the close button.
                    unsafe {
                        PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0))?;
                    }
                    None
                }
                _ => {
                    // SAFETY: Process keyboard navigation and dispatch the unmodified MSG once.
                    unsafe {
                        if !IsDialogMessageW(self.hwnd, &m).as_bool() {
                            let _ = TranslateMessage(&m);
                            DispatchMessageW(&m);
                        }
                    }
                    None
                }
            };
            if let Some(cmd) = command
                && !self.command(cmd)
            {
                return Ok(());
            }
        }
    }
}

fn can_notify(status: &Status) -> bool {
    matches!(
        status,
        Status::Watching | Status::Unconfirmed | Status::Applied | Status::Paused
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::POINT;

    struct Fixture(HWND);
    impl Drop for Fixture {
        fn drop(&mut self) {
            // SAFETY: Each test creates and destroys its own parent on this thread.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    #[test]
    #[ignore = "requires a Windows desktop"]
    fn only_the_switches_receive_clicks_in_the_settings_rows() -> Result<()> {
        let _dpi = ThreadDpi::physical_pixels()?;
        // SAFETY: The hidden test parent has no application command handlers.
        let (window, module) = unsafe {
            let module = HINSTANCE(GetModuleHandleW(None)?.0);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                WIDTH * 4,
                HEIGHT * 4,
                None,
                None,
                Some(module),
                None,
            )?;
            (Fixture(hwnd), module)
        };
        create_controls(window.0, module)?;
        for dpi in [96, 120, 144, 168, 192, 240, 288, 384] {
            position_controls(window.0, dpi)?;
            // SAFETY: Hit-test only this fixture's children, without moving the pointer.
            let hit = |x, y| unsafe { ChildWindowFromPoint(window.0, POINT { x, y }) };
            for (id, top) in [(FILTER, 179), (LOGIN, 233)] {
                // SAFETY: The control was created on the test parent above.
                let button = unsafe { GetDlgItem(Some(window.0), id as i32)? };
                let x = px(358, dpi);
                let y = px(top, dpi);
                let middle = y + px(12, dpi);
                for outside in [px(72, dpi), px(260, dpi), x - 1, x + px(46, dpi)] {
                    assert_eq!(hit(outside, middle), window.0);
                }
                assert_eq!(hit(x + px(23, dpi), y - 1), window.0);
                assert_eq!(hit(x + px(23, dpi), y + px(24, dpi)), window.0);
                for inside in [x, x + px(23, dpi), x + px(46, dpi) - 1] {
                    assert_eq!(hit(inside, middle), button);
                }
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires a Windows desktop with the notification area available"]
    fn taskbar_created_recovers_a_lost_icon_on_a_fixture_window() -> Result<()> {
        // SAFETY: All objects belong to this test thread. The stock icon is
        // shared. Neither the real GUI class nor the user's preferences are used.
        let (hwnd, icon, event) = unsafe {
            let icon = LoadIconW(None, IDI_APPLICATION)?;
            let event = RegisterWindowMessageW(w!("TaskbarCreated"));
            assert_ne!(event, 0);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("tray fixture"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )?;
            (hwnd, icon, event)
        };
        let _window = Fixture(hwnd);
        let mut app = App {
            hwnd,
            icon,
            controller: Controller::new(),
            status: Status::Disabled,
            enabled: false,
            startup: false,
            diagnostic: None,
            retry_tray: Instant::now(),
            notice_until: None,
            retry_notice: Instant::now(),
            tray: Some(Tray::new(hwnd, icon)?),
        };
        drop(app.tray.take());
        TASKBAR.store(event, Ordering::Release);
        // Deliver the notification to this fixture alone. No broadcast or shell restart.
        dispatch(hwnd, event, WPARAM(0), LPARAM(0));
        let mut msg = MSG::default();
        // SAFETY: Read just the queued recovery command for this live window.
        let posted = unsafe { PeekMessageW(&mut msg, Some(hwnd), RECREATE, RECREATE, PM_REMOVE) };
        assert!(posted.as_bool());
        app.recreate_tray();
        app.tray
            .as_mut()
            .expect("notification icon lost")
            .update("fixture")?;
        assert_eq!(app.controller.status(), Status::Disabled);
        Ok(())
    }

    #[test]
    fn compatibility_notices_only_apply_to_live_sessions() {
        for status in [
            Status::Watching,
            Status::Unconfirmed,
            Status::Applied,
            Status::Paused,
        ] {
            assert!(can_notify(&status));
        }
        for status in [
            Status::Checking,
            Status::Waiting,
            Status::Restoring,
            Status::Unsupported,
            Status::Disabled,
            Status::Error("fixture".into()),
        ] {
            assert!(!can_notify(&status));
        }
    }

    #[test]
    fn controls_do_not_overlap_at_common_display_scales() {
        for dpi in [96, 120, 144, 168, 192, 240, 288] {
            for (i, &(_, _, [x, y, w, h])) in CONTROLS.iter().enumerate() {
                assert!(px(x, dpi) + px(w, dpi) <= px(WIDTH, dpi));
                assert!(px(y, dpi) + px(h, dpi) <= px(HEIGHT, dpi));
                for &(_, _, [a, b, c, d]) in &CONTROLS[..i] {
                    assert!(
                        px(x, dpi) + px(w, dpi) <= px(a, dpi)
                            || px(a, dpi) + px(c, dpi) <= px(x, dpi)
                            || px(y, dpi) + px(h, dpi) <= px(b, dpi)
                            || px(b, dpi) + px(d, dpi) <= px(y, dpi)
                    );
                }
            }
        }
    }

    #[test]
    fn only_confirmed_application_displays_the_active_status() {
        let active = paint::View::new(&Status::Applied, true, false);
        for state in [
            Status::Checking,
            Status::Waiting,
            Status::Watching,
            Status::Unconfirmed,
            Status::Paused,
            Status::Restoring,
            Status::Unsupported,
            Status::Disabled,
            Status::Error("error".into()),
        ] {
            assert_ne!(paint::View::new(&state, true, false).title, active.title);
        }
    }
}
