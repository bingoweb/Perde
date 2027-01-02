//! Win32 window: main screen (title, status dot, primary button, Ayarlar)
//! and the settings screen, drawn with the colours and sizes of docs/DESIGN.md.

#[cfg(windows)]
mod platform {

    use crate::app::{App, Switch};
    use crate::config::{self, Config, validate};
    use crate::model::ConnectionState;
    use crate::panel::{self, Command, End, Panel};
    use crate::text;
    use crate::tray::{TIMER_POLL, TRAY_CALLBACK, Tray};
    use crate::{BUTTON_HEIGHT, MARGIN, WINDOW_HEIGHT, WINDOW_WIDTH};
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::ptr::{null, null_mut};
    use std::sync::LazyLock;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, RECT,
        WPARAM,
    };
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush,
        DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_END_ELLIPSIS, DT_RIGHT, DT_SINGLELINE,
        DT_VCENTER, DeleteObject, DrawTextW, Ellipse, EndPaint, FF_SWISS, FillRect, HBRUSH, HDC,
        HFONT, InvalidateRect, OUT_DEFAULT_PRECIS, PAINTSTRUCT, RoundRect, SelectObject,
        SetBkColor, SetBkMode, SetTextColor, TRANSPARENT, UpdateWindow,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRect, AppendMenuW, ChangeWindowMessageFilterEx, CreatePopupMenu,
        CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW,
        ES_AUTOHSCROLL, ES_LEFT, ES_PASSWORD, FindWindowW, GetClientRect, GetCursorPos,
        GetMessageW, GetWindowTextW, IDC_ARROW, IDYES, IsIconic, IsWindowVisible, LoadCursorW,
        MB_DEFBUTTON2, MB_ICONERROR, MB_ICONWARNING, MB_SETFOREGROUND, MB_YESNO, MF_SEPARATOR,
        MF_STRING, MSG, MSGFLT_ALLOW, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassExW,
        RegisterWindowMessageW, SW_HIDE, SW_RESTORE, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOZORDER, SendMessageW, SetForegroundWindow, SetTimer, SetWindowPos, SetWindowTextW,
        ShowWindow, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage,
        WM_APP, WM_CLOSE, WM_CTLCOLOREDIT, WM_DESTROY, WM_ENDSESSION, WM_ERASEBKGND,
        WM_LBUTTONDOWN, WM_LBUTTONUP, WM_PAINT, WM_RBUTTONUP, WM_SETFONT, WM_TIMER, WNDCLASSEXW,
        WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE, WS_MINIMIZEBOX, WS_OVERLAPPED,
        WS_SYSMENU,
    };

    const COLOR_BG: u32 = 0x0017_1412;
    const COLOR_SURFACE: u32 = 0x001B_1E24;
    const COLOR_BORDER: u32 = 0x0038_2F2A;
    const COLOR_TEXT: u32 = 0x00ED_EAE8;
    const COLOR_MUTED: u32 = 0x009E_948B;
    const COLOR_ACCENT: u32 = 0x00F6_823B;
    const COLOR_WHITE: u32 = 0x00FF_FFFF;
    const COLOR_DANGER: u32 = 0x0071_71F8;

    const MENU_SHOW: usize = 1;
    const MENU_EXIT: usize = 3;

    /// Sent by a second Perde: come to the front.
    const SHOW_REQUEST: u32 = WM_APP + 2;
    /// Polls between two looks at the counters, and between two saves of them.
    const LOOK_EVERY: u32 = 10;
    const SAVE_EVERY: u32 = 600;
    /// Polls between two messages of the page that compares both sides.
    const COMPARE_EVERY: u32 = 2;
    /// The same for the map.
    const MAP_EVERY: u32 = 5;
    /// After more crashes than this the plain window takes over until the next start.
    const MAX_CRASHES: u32 = 3;

    const EDIT_URL_Y: i32 = 62;
    const EDIT_TOKEN_Y: i32 = 110;
    const EDIT_HEIGHT: i32 = 26;

    /// Client-area height of the settings screen (two extra checkbox rows).
    const SETTINGS_HEIGHT: i32 = 350;
    /// Top of the two checkbox rows in the settings screen.
    const KILL_ROW_Y: i32 = 150;
    const AUTO_ROW_Y: i32 = 182;
    const CHECKBOX_SIZE: i32 = 16;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn make_font(height: i32, weight: i32, face_name: &str) -> HFONT {
        let face = wide(face_name);
        let fallback = wide("Segoe UI");
        unsafe {
            let font = CreateFontW(
                height,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                u32::from(DEFAULT_CHARSET),
                u32::from(OUT_DEFAULT_PRECIS),
                u32::from(CLIP_DEFAULT_PRECIS),
                u32::from(CLEARTYPE_QUALITY),
                u32::from(DEFAULT_PITCH | FF_SWISS),
                face.as_ptr(),
            );
            if font.is_null() {
                CreateFontW(
                    height,
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    u32::from(DEFAULT_CHARSET),
                    u32::from(OUT_DEFAULT_PRECIS),
                    u32::from(CLIP_DEFAULT_PRECIS),
                    u32::from(CLEARTYPE_QUALITY),
                    u32::from(DEFAULT_PITCH | FF_SWISS),
                    fallback.as_ptr(),
                )
            } else {
                font
            }
        }
    }

    struct Fonts {
        title: HFONT,
        body: HFONT,
        bold: HFONT,
        small: HFONT,
    }

    impl Fonts {
        fn create() -> Self {
            Self {
                title: make_font(-22, 600, "Segoe UI Variable Display"),
                body: make_font(-14, 400, "Segoe UI Variable Text"),
                bold: make_font(-14, 600, "Segoe UI Variable Text"),
                small: make_font(-12, 400, "Segoe UI Variable Text"),
            }
        }

        fn destroy(&self) {
            unsafe {
                DeleteObject(self.title);
                DeleteObject(self.body);
                DeleteObject(self.bold);
                DeleteObject(self.small);
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Screen {
        Main,
        Settings,
    }

    struct Ui {
        app: App,
        screen: Screen,
        error: Option<&'static str>,
        edit_url: HWND,
        edit_token: HWND,
        tray: Option<Tray>,
        hwnd: HWND,
        tooltip: &'static str,
        fonts: Fonts,
        check_kill: bool,
        check_auto: bool,
        /// Held while this is the running Perde.
        instance: Option<Instance>,
        /// The screen, while it is open.
        panel: Option<Panel>,
        /// The screen cannot run on this computer: this window stands in for it.
        plain: bool,
        /// Times the screen went down without being asked to.
        crashes: u32,
        polls: u32,
        /// What the screen was last told in full.
        told: (u64, u64),
    }

    thread_local! {
        static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
    }

    fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        // Synchronous control notifications can re-enter the window procedure.
        // A nested poll may wait for the next timer tick.
        UI.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
    }

    fn invalidate(hwnd: HWND) {
        unsafe {
            InvalidateRect(hwnd, null(), 1);
        }
    }

    fn set_text(hwnd: HWND, value: &str) {
        let w = wide(value);
        unsafe {
            SetWindowTextW(hwnd, w.as_ptr());
        }
    }

    fn get_text(hwnd: HWND) -> String {
        let mut buf = vec![0u16; 1024];
        let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), 1024) };
        let len = usize::try_from(n.max(0)).unwrap_or(0).min(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }

    fn edit_brush() -> HBRUSH {
        static BRUSH: LazyLock<usize> =
            LazyLock::new(|| unsafe { CreateSolidBrush(COLOR_SURFACE) as usize });
        *BRUSH as HBRUSH
    }

    unsafe fn fill(hdc: HDC, rect: &RECT, color: u32) {
        unsafe {
            let brush: HBRUSH = CreateSolidBrush(color);
            FillRect(hdc, rect, brush);
            DeleteObject(brush);
        }
    }

    unsafe fn draw_text(hdc: HDC, rect: &RECT, value: &str, color: u32, font: HFONT, flags: u32) {
        let text = wide(value);
        unsafe {
            let old_font = SelectObject(hdc, font);
            SetBkMode(hdc, TRANSPARENT as i32);
            SetTextColor(hdc, color);
            let mut target = *rect;
            DrawTextW(hdc, text.as_ptr(), -1, &raw mut target, flags);
            SelectObject(hdc, old_font);
        }
    }

    unsafe fn draw_button(hdc: HDC, rect: &RECT, label: &str, primary: bool, font: HFONT) {
        unsafe {
            let brush = CreateSolidBrush(if primary { COLOR_ACCENT } else { COLOR_SURFACE });
            let old_brush = SelectObject(hdc, brush);
            let pen = windows_sys::Win32::Graphics::Gdi::CreatePen(
                0,
                1,
                if primary { COLOR_ACCENT } else { COLOR_BORDER },
            );
            let old_pen = SelectObject(hdc, pen);
            RoundRect(hdc, rect.left, rect.top, rect.right, rect.bottom, 16, 16);
            SelectObject(hdc, old_pen);
            SelectObject(hdc, old_brush);
            DeleteObject(pen);
            DeleteObject(brush);
            let color = if primary { COLOR_WHITE } else { COLOR_TEXT };
            draw_text(
                hdc,
                rect,
                label,
                color,
                font,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }
    }

    fn primary_rect(rc: &RECT) -> RECT {
        RECT {
            left: MARGIN,
            top: rc.bottom - MARGIN - BUTTON_HEIGHT,
            right: rc.right - MARGIN,
            bottom: rc.bottom - MARGIN,
        }
    }

    fn settings_link_rect(rc: &RECT) -> RECT {
        RECT {
            left: rc.right - MARGIN - 80,
            top: 22,
            right: rc.right - MARGIN,
            bottom: 44,
        }
    }

    fn save_rect() -> RECT {
        RECT {
            left: MARGIN,
            top: SETTINGS_HEIGHT - MARGIN - BUTTON_HEIGHT,
            right: 190,
            bottom: SETTINGS_HEIGHT - MARGIN,
        }
    }

    fn cancel_rect() -> RECT {
        RECT {
            left: 202,
            top: SETTINGS_HEIGHT - MARGIN - BUTTON_HEIGHT,
            right: WINDOW_WIDTH - MARGIN,
            bottom: SETTINGS_HEIGHT - MARGIN,
        }
    }

    fn check_row(y: i32) -> RECT {
        RECT {
            left: MARGIN,
            top: y - 4,
            right: WINDOW_WIDTH - MARGIN,
            bottom: y + 24,
        }
    }

    fn checkbox_rect(y: i32) -> RECT {
        RECT {
            left: MARGIN,
            top: y,
            right: MARGIN + CHECKBOX_SIZE,
            bottom: y + CHECKBOX_SIZE,
        }
    }

    unsafe fn draw_checkbox(hdc: HDC, y: i32, checked: bool, label: &str, font: HFONT) {
        unsafe {
            let box_rect = checkbox_rect(y);
            fill(hdc, &box_rect, COLOR_SURFACE);
            let border = CreateSolidBrush(COLOR_BORDER);
            let old = SelectObject(hdc, border);
            windows_sys::Win32::Graphics::Gdi::FrameRect(hdc, &raw const box_rect, border);
            SelectObject(hdc, old);
            DeleteObject(border);
            if checked {
                let inner = RECT {
                    left: box_rect.left + 4,
                    top: box_rect.top + 4,
                    right: box_rect.right - 4,
                    bottom: box_rect.bottom - 4,
                };
                fill(hdc, &inner, COLOR_ACCENT);
            }
            let label_rect = RECT {
                left: MARGIN + CHECKBOX_SIZE + 10,
                top: y - 2,
                right: WINDOW_WIDTH - MARGIN,
                bottom: y + CHECKBOX_SIZE + 2,
            };
            draw_text(
                hdc,
                &label_rect,
                label,
                COLOR_TEXT,
                font,
                DT_SINGLELINE | DT_VCENTER,
            );
        }
    }

    fn inside(rect: &RECT, x: i32, y: i32) -> bool {
        x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
    }

    unsafe fn paint_main(hdc: HDC, rc: &RECT, app: &App, fonts: &Fonts) {
        let (state, detail) = (app.state(), app.detail_line());
        unsafe {
            let title_rect = RECT {
                left: MARGIN,
                top: 20,
                right: rc.right - MARGIN,
                bottom: 52,
            };
            draw_text(
                hdc,
                &title_rect,
                text::APP_NAME,
                COLOR_TEXT,
                fonts.title,
                DT_SINGLELINE,
            );

            let link_rect = settings_link_rect(rc);
            draw_text(
                hdc,
                &link_rect,
                text::BUTTON_SETTINGS,
                COLOR_MUTED,
                fonts.body,
                DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
            );

            let dot = CreateSolidBrush(state.dot_color());
            let old = SelectObject(hdc, dot);
            Ellipse(hdc, MARGIN, 62, MARGIN + 8, 70);
            SelectObject(hdc, old);
            DeleteObject(dot);

            let status_color = match state {
                ConnectionState::Error => COLOR_DANGER,
                ConnectionState::Connected => COLOR_TEXT,
                ConnectionState::Disconnected | ConnectionState::Connecting => COLOR_MUTED,
            };
            let status_rect = RECT {
                left: MARGIN + 16,
                top: 56,
                right: rc.right - MARGIN,
                bottom: 80,
            };
            draw_text(
                hdc,
                &status_rect,
                state.status_text(),
                status_color,
                fonts.body,
                DT_SINGLELINE | DT_VCENTER,
            );

            if !detail.is_empty() {
                let detail_rect = RECT {
                    left: MARGIN,
                    top: 84,
                    right: rc.right - MARGIN,
                    bottom: 102,
                };
                draw_text(
                    hdc,
                    &detail_rect,
                    &detail,
                    COLOR_MUTED,
                    fonts.small,
                    DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
                );
            }

            let button = primary_rect(rc);
            draw_button(hdc, &button, app.button_label(), true, fonts.bold);
        }
    }

    unsafe fn paint_settings(
        hdc: HDC,
        rc: &RECT,
        error: Option<&'static str>,
        check_kill: bool,
        check_auto: bool,
        fonts: &Fonts,
    ) {
        unsafe {
            let heading = RECT {
                left: MARGIN,
                top: 12,
                right: rc.right - MARGIN,
                bottom: 40,
            };
            draw_text(
                hdc,
                &heading,
                text::BUTTON_SETTINGS,
                COLOR_TEXT,
                fonts.title,
                DT_SINGLELINE,
            );

            let url_label = RECT {
                left: MARGIN,
                top: 46,
                right: rc.right - MARGIN,
                bottom: 62,
            };
            draw_text(
                hdc,
                &url_label,
                text::LABEL_SERVER_URL,
                COLOR_TEXT,
                fonts.body,
                DT_SINGLELINE,
            );
            let token_label = RECT {
                left: MARGIN,
                top: 94,
                right: rc.right - MARGIN,
                bottom: 110,
            };
            draw_text(
                hdc,
                &token_label,
                text::LABEL_TOKEN,
                COLOR_TEXT,
                fonts.body,
                DT_SINGLELINE,
            );

            draw_checkbox(
                hdc,
                KILL_ROW_Y,
                check_kill,
                text::LABEL_KILL_SWITCH,
                fonts.body,
            );
            draw_checkbox(
                hdc,
                AUTO_ROW_Y,
                check_auto,
                text::LABEL_AUTO_START,
                fonts.body,
            );

            if let Some(message) = error {
                let error_rect = RECT {
                    left: MARGIN,
                    top: 212,
                    right: rc.right - MARGIN,
                    bottom: 232,
                };
                draw_text(
                    hdc,
                    &error_rect,
                    message,
                    COLOR_DANGER,
                    fonts.body,
                    DT_SINGLELINE,
                );
            }

            draw_button(hdc, &save_rect(), text::BUTTON_SAVE, true, fonts.bold);
            draw_button(hdc, &cancel_rect(), text::BUTTON_CANCEL, false, fonts.bold);
        }
    }

    unsafe fn paint(hwnd: HWND) {
        unsafe {
            let mut ps: PAINTSTRUCT = zeroed();
            let hdc = BeginPaint(hwnd, &raw mut ps);
            let mut rc: RECT = zeroed();
            GetClientRect(hwnd, &raw mut rc);
            fill(hdc, &rc, COLOR_BG);
            with_ui(|ui| match ui.screen {
                Screen::Main => {
                    paint_main(hdc, &rc, &ui.app, &ui.fonts);
                }
                Screen::Settings => {
                    paint_settings(hdc, &rc, ui.error, ui.check_kill, ui.check_auto, &ui.fonts)
                }
            });
            EndPaint(hwnd, &raw const ps);
        }
    }

    fn show_edits(ui: &Ui, show: bool) {
        let command = if show { SW_SHOW } else { SW_HIDE };
        unsafe {
            ShowWindow(ui.edit_url, command);
            ShowWindow(ui.edit_token, command);
        }
    }

    fn resize_client(hwnd: HWND, client_height: i32) {
        unsafe {
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let mut frame = RECT {
                left: 0,
                top: 0,
                right: WINDOW_WIDTH,
                bottom: client_height,
            };
            AdjustWindowRect(&raw mut frame, style, 0);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                frame.right - frame.left,
                frame.bottom - frame.top,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        invalidate(hwnd);
    }

    fn open_settings(ui: &mut Ui) {
        ui.screen = Screen::Settings;
        ui.error = None;
        let config = ui.app.config().clone();
        ui.check_kill = config.kill_switch;
        ui.check_auto = config.auto_start;
        set_text(ui.edit_url, &config.server_url);
        set_text(ui.edit_token, &config.token);
        resize_client(ui.hwnd, SETTINGS_HEIGHT);
        show_edits(ui, true);
        unsafe {
            SetFocus(ui.edit_url);
        }
        invalidate(ui.hwnd);
    }

    fn close_settings(ui: &mut Ui) {
        show_edits(ui, false);
        ui.screen = Screen::Main;
        ui.error = None;
        // The form was opened from the screen: back to it.
        if ui.panel.is_some() {
            unsafe { ShowWindow(ui.hwnd, SW_HIDE) };
        }
        resize_client(ui.hwnd, WINDOW_HEIGHT);
        unsafe {
            SetFocus(ui.hwnd);
        }
        invalidate(ui.hwnd);
    }

    fn save_settings(ui: &mut Ui) {
        let server_url = get_text(ui.edit_url).trim().to_owned();
        let token = get_text(ui.edit_token).trim().to_owned();
        match validate(&server_url, &token) {
            Err(err) => {
                ui.error = Some(err.message());
                invalidate(ui.hwnd);
            }
            Ok(()) => {
                let config = Config {
                    server_url,
                    token,
                    kill_switch: ui.check_kill,
                    auto_start: ui.check_auto,
                    shape: ui.app.config().shape,
                    places: ui.app.config().places.clone(),
                };
                if let Err(message) = store(&mut ui.app, config) {
                    ui.error = Some(message);
                    invalidate(ui.hwnd);
                    return;
                }
                close_settings(ui);
            }
        }
    }

    /// Save a configuration and work with it from now on.
    fn store(app: &mut App, config: Config) -> Result<(), &'static str> {
        let previous = app.config();
        let was_enabled = previous.auto_start && !previous.server_url.is_empty();
        if config.auto_start
            && !std::env::current_exe().is_ok_and(|exe| crate::autostart::may_start(&exe))
        {
            return Err(text::ERROR_STARTUP_PORTABLE);
        }
        if crate::autostart::reconcile(config.auto_start).is_err() {
            return Err(text::ERROR_STARTUP);
        }
        if config::save(&config).is_err() {
            return Err(if crate::autostart::reconcile(was_enabled).is_ok() {
                text::ERROR_SAVE
            } else {
                text::ERROR_STARTUP
            });
        }
        app.update_config(config);
        Ok(())
    }

    fn refresh_tray(ui: &mut Ui) {
        let tooltip = ui.app.state().tooltip();
        if tooltip != ui.tooltip {
            if let Some(tray) = &ui.tray {
                tray.set_tooltip(tooltip);
            }
            ui.tooltip = tooltip;
        }
    }

    fn on_click(x: i32, y: i32) {
        let hwnd = with_ui(|ui| {
            match ui.screen {
                Screen::Main => {
                    let mut rc: RECT = unsafe { zeroed() };
                    unsafe {
                        GetClientRect(ui.hwnd, &raw mut rc);
                    }
                    if inside(&primary_rect(&rc), x, y) {
                        ui.app.toggle();
                        refresh_tray(ui);
                        invalidate(ui.hwnd);
                    } else if inside(&settings_link_rect(&rc), x, y) {
                        open_settings(ui);
                    }
                }
                Screen::Settings => {
                    if inside(&save_rect(), x, y) {
                        save_settings(ui);
                    } else if inside(&cancel_rect(), x, y) {
                        close_settings(ui);
                    } else if inside(&check_row(KILL_ROW_Y), x, y) {
                        ui.check_kill = !ui.check_kill;
                        invalidate(ui.hwnd);
                    } else if inside(&check_row(AUTO_ROW_Y), x, y) {
                        ui.check_auto = !ui.check_auto;
                        invalidate(ui.hwnd);
                    }
                }
            }
            ui.hwnd
        });
        let _ = hwnd;
    }

    fn show_window(hwnd: HWND) {
        unsafe {
            // SW_SHOW leaves a minimised window minimised.
            let how = if IsIconic(hwnd) != 0 {
                SW_RESTORE
            } else {
                SW_SHOW
            };
            ShowWindow(hwnd, how);
            SetForegroundWindow(hwnd);
        }
    }

    /// Open the screen or bring it forward; where it cannot run, the plain window.
    fn show_perde(hwnd: HWND) {
        let shown = with_ui(|ui| {
            if ui.plain || ui.screen == Screen::Settings {
                return false;
            }
            if let Some(panel) = &ui.panel {
                panel.show();
                return true;
            }
            ui.panel = ui.app.runtime().as_ref().and_then(Panel::open);
            ui.plain = ui.panel.is_none();
            !ui.plain
        });
        if shown == Some(false) {
            show_window(hwnd);
        }
    }

    fn toggle_window(hwnd: HWND) {
        unsafe {
            if IsWindowVisible(hwnd) != 0 {
                ShowWindow(hwnd, SW_HIDE);
            } else {
                show_perde(hwnd);
            }
        }
    }

    /// Ask with the program's own window: no other program can answer for the user.
    /// One question at a time; what is asked for meanwhile is refused.
    fn confirmed(question: &str) -> bool {
        static ASKING: AtomicBool = AtomicBool::new(false);
        if ASKING.swap(true, Ordering::Relaxed) {
            return false;
        }
        let (question, title) = (wide(question), wide(text::APP_NAME));
        let style = MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_SETFOREGROUND;
        // SAFETY: both strings are NUL-terminated and outlive the call.
        let yes =
            unsafe { MessageBoxW(null_mut(), question.as_ptr(), title.as_ptr(), style) == IDYES };
        ASKING.store(false, Ordering::Relaxed);
        yes
    }

    /// Change one of the two switches on behalf of the screen.
    fn switch(change: impl FnOnce(&mut Config)) {
        let failed = with_ui(|ui| {
            let mut config = ui.app.config().clone();
            change(&mut config);
            let failed = store(&mut ui.app, config).err();
            if let Some(panel) = &ui.panel {
                panel.send(panel::live(&ui.app));
            }
            failed
        });
        if let Some(message) = failed.flatten() {
            show_error(message);
        }
    }

    /// Nothing here may run inside a borrow of UI: the questions pump messages.
    fn obey(hwnd: HWND, command: Command) {
        match command {
            Command::Hello => {
                with_ui(|ui| {
                    // A page that starts again asks again.
                    ui.app.stop_looking();
                    ui.told = ui.app.history().mark();
                    if let Some(panel) = &ui.panel {
                        panel.send(panel::all(&ui.app));
                        panel.send(panel::live(&ui.app));
                    }
                });
            }
            Command::Toggle => {
                with_ui(|ui| {
                    ui.app.toggle();
                    refresh_tray(ui);
                    if let Some(panel) = &ui.panel {
                        panel.send(panel::live(&ui.app));
                    }
                });
                invalidate(hwnd);
            }
            Command::KillSwitch(on) => {
                if on || confirmed(text::CONFIRM_KILL_SWITCH) {
                    switch(|config| config.kill_switch = on);
                }
            }
            Command::AutoStart(on) => {
                if on || confirmed(text::CONFIRM_AUTO_START) {
                    switch(|config| config.auto_start = on);
                }
            }
            Command::Shape(on) => switch(|config| config.shape = on),
            Command::Compare(on) => {
                with_ui(|ui| ui.app.compare(on));
            }
            Command::Map(on) => {
                with_ui(|ui| ui.app.follow_map(on));
            }
            Command::Server => {
                with_ui(|ui| {
                    if ui.screen == Screen::Main {
                        open_settings(ui);
                    }
                });
                show_window(hwnd);
            }
        }
    }

    /// Count, tell the screen, and hear what it wants.
    fn serve_panel(hwnd: HWND, changed: bool) {
        let (commands, ended) = with_ui(|ui| {
            ui.polls = ui.polls.wrapping_add(1);
            let look = ui.polls.is_multiple_of(LOOK_EVERY);
            if look || changed {
                ui.app.observe(crate::history::unix_now());
                if let Some(percent) = ui.app.quota_warning()
                    && let Some(tray) = &ui.tray
                {
                    tray.notify(text::QUOTA_TITLE, &text::quota_notice(percent));
                }
            }
            if ui.polls.is_multiple_of(SAVE_EVERY) {
                ui.app.save_history();
            }
            let Some(panel) = &mut ui.panel else {
                return Default::default();
            };
            let commands = panel.commands();
            if look || changed {
                let mark = ui.app.history().mark();
                if mark != ui.told {
                    ui.told = mark;
                    panel.send(panel::all(&ui.app));
                }
                panel.send(panel::live(&ui.app));
            }
            if ui.polls.is_multiple_of(COMPARE_EVERY)
                && let Some(message) = ui.app.comparison()
            {
                panel.send(message);
            }
            if ui.polls.is_multiple_of(MAP_EVERY)
                && let Some(message) = ui.app.mapped()
            {
                panel.send(message);
            }
            let ended = panel.ended();
            if let Some(end) = ended {
                ui.panel = None;
                ui.app.stop_looking();
                ui.crashes += u32::from(end == End::Crashed);
                ui.plain |= end == End::NeverReady || ui.crashes > MAX_CRASHES;
            }
            (commands, ended)
        })
        .unwrap_or_default();
        for command in commands {
            obey(hwnd, command);
        }
        if matches!(ended, Some(End::NeverReady | End::Crashed)) {
            show_perde(hwnd);
        }
    }

    /// True while the window is on the screen, not in the tray or minimised.
    fn window_open(hwnd: HWND) -> bool {
        with_ui(|ui| ui.panel.is_some()).unwrap_or_default()
            || unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 }
    }

    fn revert(installed: crate::update::Installed) {
        if let Err(err) = installed.revert() {
            crate::update::note_failure(&err);
        }
    }

    /// Install the downloaded release now and hand over to it.
    fn install_update(hwnd: HWND) {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        // A failure here is tried again after the next check.
        let installed =
            match crate::update::apply_pending_update(&crate::update::update_dir(), &exe) {
                Ok(Some(installed)) => installed,
                Ok(None) => return,
                Err(err) => return crate::update::note_failure(&err),
            };
        let open = window_open(hwnd);
        let Some(mut ui) = take_ui() else {
            return revert(installed);
        };
        // The new version opens its own screen and goes on counting.
        let had_panel = ui.panel.take().is_some();
        ui.app.stop_looking();
        ui.app.save_history();
        let shown = unsafe { IsWindowVisible(hwnd) } != 0;
        // The old window must not stand frozen beside the new one.
        unsafe { ShowWindow(hwnd, SW_HIDE) };
        if let Some(mut tray) = ui.tray.take() {
            tray.remove();
        }
        // The successor must find the instance free.
        ui.instance = None;
        let args = crate::successor_args(open, ui.app.wants_connection());
        let version = installed.version.clone();
        let switch = ui.app.switch_to_update(
            || crate::handover::start_successor(&exe, &args),
            || revert(installed),
        );
        if switch == Switch::Done {
            crate::update::clear_failure();
            unsafe { DestroyWindow(hwnd) };
            return;
        }
        if switch == Switch::Failed {
            crate::update::note_failure(&format!("{version} did not start"));
            ui.app.reject_update(version);
        }
        // This version is still in memory and carries on.
        ui.instance = claim_single_instance();
        ui.tray = Tray::new(hwnd, ui.tooltip);
        if shown {
            unsafe { ShowWindow(hwnd, SW_SHOW) };
        }
        refresh_tray(&mut ui);
        UI.with(|cell| *cell.borrow_mut() = Some(ui));
        invalidate(hwnd);
        if had_panel {
            show_perde(hwnd);
        }
    }

    // TrackPopupMenu pumps messages and DestroyWindow sends WM_DESTROY
    // synchronously. Neither may run inside a mutable borrow of UI.
    fn show_menu(hwnd: HWND) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let show = wide(text::TRAY_SHOW);
            let exit = wide(text::TRAY_EXIT);
            AppendMenuW(menu, MF_STRING, MENU_SHOW, show.as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, MENU_EXIT, exit.as_ptr());
            let mut pt = zeroed();
            GetCursorPos(&raw mut pt);
            SetForegroundWindow(hwnd);
            let command = TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                pt.x,
                pt.y,
                0,
                hwnd,
                null(),
            );
            DestroyMenu(menu);
            match command as usize {
                MENU_SHOW => show_perde(hwnd),
                MENU_EXIT => {
                    DestroyWindow(hwnd);
                }
                _ => {}
            }
        }
    }

    fn taskbar_created() -> u32 {
        static MESSAGE: LazyLock<u32> = LazyLock::new(|| {
            let name = wide("TaskbarCreated");
            // SAFETY: name is NUL-terminated and outlives the call.
            unsafe { RegisterWindowMessageW(name.as_ptr()) }
        });
        *MESSAGE
    }

    /// Take the UI out for shutdown; `None` when it is gone or in use.
    fn take_ui() -> Option<Ui> {
        UI.with(|cell| cell.try_borrow_mut().ok()?.take())
    }

    /// Release everything the client holds. False when the firewall could not be
    /// restored.
    fn finish(mut ui: Ui) -> bool {
        if let Some(mut tray) = ui.tray.take() {
            tray.remove();
        }
        ui.panel = None;
        ui.app.stop_looking();
        ui.app.save_history();
        let restored = ui.app.shutdown();
        ui.fonts.destroy();
        restored
    }

    fn show_error(message: &str) {
        let (message, title) = (wide(message), wide(text::APP_NAME));
        // SAFETY: both strings are NUL-terminated and outlive the call.
        unsafe {
            MessageBoxW(null_mut(), message.as_ptr(), title.as_ptr(), MB_ICONERROR);
        }
    }

    unsafe extern "system" fn wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_PAINT => {
                unsafe { paint(hwnd) };
                0
            }
            WM_ERASEBKGND => {
                unsafe {
                    let mut rc: RECT = zeroed();
                    GetClientRect(hwnd, &raw mut rc);
                    fill(wparam as HDC, &rc, COLOR_BG);
                }
                1
            }
            WM_LBUTTONDOWN => {
                let x = i32::from((lparam & 0xFFFF) as u16 as i16);
                let y = i32::from(((lparam >> 16) & 0xFFFF) as u16 as i16);
                on_click(x, y);
                0
            }
            WM_CTLCOLOREDIT => {
                let hdc = wparam as HDC;
                unsafe {
                    SetBkColor(hdc, COLOR_SURFACE);
                    SetTextColor(hdc, COLOR_TEXT);
                }
                edit_brush() as LRESULT
            }
            WM_TIMER => {
                if wparam == TIMER_POLL {
                    let (changed, update) = with_ui(|ui| {
                        let changed = ui.app.poll();
                        if changed {
                            refresh_tray(ui);
                        }
                        // A half-typed setting is never thrown away for an update.
                        let typing = ui.screen == Screen::Settings
                            && unsafe { IsWindowVisible(ui.hwnd) } != 0;
                        (changed, ui.app.take_update(typing))
                    })
                    .unwrap_or_default();
                    if changed {
                        invalidate(hwnd);
                    }
                    serve_panel(hwnd, changed);
                    if update {
                        install_update(hwnd);
                    }
                }
                0
            }
            SHOW_REQUEST => {
                show_perde(hwnd);
                0
            }
            TRAY_CALLBACK => {
                match (lparam & 0xFFFF) as u32 {
                    WM_LBUTTONUP => {
                        toggle_window(hwnd);
                    }
                    WM_RBUTTONUP => {
                        show_menu(hwnd);
                    }
                    _ => {}
                }
                0
            }
            WM_CLOSE => {
                unsafe {
                    ShowWindow(hwnd, SW_HIDE);
                }
                0
            }
            WM_DESTROY => {
                unsafe {
                    PostQuitMessage(0);
                }
                0
            }
            // Windows is signing out or shutting down: the process ends without
            // returning to the message loop, so restore the machine here.
            WM_ENDSESSION if wparam != 0 => {
                if let Some(ui) = take_ui() {
                    finish(ui);
                }
                0
            }
            // Explorer started (again) and forgot every tray icon.
            _ if msg == taskbar_created() => {
                with_ui(|ui| {
                    if let Some(tray) = &mut ui.tray {
                        tray.add(ui.tooltip);
                    }
                });
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    #[cfg(test)]
    #[test]
    fn nested_poll_does_not_panic_or_keep_the_ui_borrowed() {
        UI.with(|cell| {
            let outer = cell.borrow_mut();
            // No real HWND is needed: an unavailable poll must not invalidate it.
            let result = unsafe { wndproc(null_mut(), WM_TIMER, TIMER_POLL, 0) };
            assert_eq!(result, 0);
            drop(outer);
            assert!(cell.try_borrow_mut().is_ok());
        });
    }

    fn create_edit(
        instance: windows_sys::Win32::Foundation::HINSTANCE,
        hwnd: HWND,
        y: i32,
        password: bool,
        font: HFONT,
    ) -> HWND {
        let class = wide("EDIT");
        let empty = wide("");
        let mut style = WS_CHILD | WS_BORDER | ES_AUTOHSCROLL as u32;
        if password {
            style |= ES_PASSWORD as u32;
        } else {
            style |= ES_LEFT as u32;
        }
        let edit = unsafe {
            CreateWindowExW(
                WS_EX_CLIENTEDGE,
                class.as_ptr(),
                empty.as_ptr(),
                style,
                MARGIN,
                y,
                WINDOW_WIDTH - 2 * MARGIN,
                EDIT_HEIGHT,
                hwnd,
                null_mut(),
                instance,
                null_mut(),
            )
        };
        unsafe {
            SendMessageW(edit, WM_SETFONT, font as WPARAM, 1);
        }
        edit
    }

    /// The per-session instance mutex, held until dropped.
    struct Instance(HANDLE);

    impl Drop for Instance {
        fn drop(&mut self) {
            // SAFETY: this value owns the handle.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    /// Claim the per-session instance mutex. A second client would fight the
    /// first one over WinDivert, the bridge port and the firewall rules, so it
    /// brings the existing window forward and exits instead. A client without a
    /// window is still closing down and is waited for.
    fn claim_single_instance() -> Option<Instance> {
        let name = wide("Local\\PerdeClientInstance");
        let class_name = wide("PerdeMainWindow");
        for _ in 0..50 {
            // SAFETY: both names are NUL-terminated and outlive the calls.
            unsafe {
                let handle = CreateMutexW(null(), 0, name.as_ptr());
                let exists = GetLastError() == ERROR_ALREADY_EXISTS;
                if handle.is_null() {
                    break;
                }
                let instance = Instance(handle);
                if !exists {
                    return Some(instance);
                }
                drop(instance);
                let existing = FindWindowW(class_name.as_ptr(), null());
                if !existing.is_null() {
                    PostMessageW(existing, SHOW_REQUEST, 0, 0);
                    return None;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        // Any program of the user can hold this name: never close without a word.
        show_error(text::ERROR_ALREADY_RUNNING);
        None
    }

    /// Start the desktop application and block until it exits.
    pub fn run() {
        let Some(mut instance) = claim_single_instance() else {
            return;
        };
        let args: Vec<String> = std::env::args().skip(1).collect();
        let in_tray = args.iter().any(|arg| arg == crate::TRAY_FLAG);
        let offline = args.iter().any(|arg| arg == crate::OFFLINE_FLAG);
        let mut rejected = None;
        if let Ok(exe) = std::env::current_exe() {
            match crate::update::apply_pending_update(&crate::update::update_dir(), &exe) {
                Ok(None) => {}
                Ok(Some(installed)) => {
                    // This process still runs the old code: hand over to the new file.
                    drop(instance);
                    let args = crate::successor_args(!in_tray, !offline);
                    if crate::handover::start_successor(&exe, &args) {
                        crate::update::clear_failure();
                        return;
                    }
                    // Put the working version back and carry on with it.
                    crate::update::note_failure(&format!("{} did not start", installed.version));
                    rejected = Some(installed.version.clone());
                    revert(installed);
                    let Some(again) = claim_single_instance() else {
                        return;
                    };
                    instance = again;
                }
                Err(err) => {
                    crate::update::note_failure(&err);
                    show_error(text::ERROR_UPDATE);
                }
            }
        }
        let config = config::load();
        let config_default_kill = config.kill_switch;
        let config_default_auto = config.auto_start;
        let app = App::new(config);
        if let Some(version) = rejected {
            app.reject_update(version);
        }
        let tooltip = app.state().tooltip();
        unsafe {
            let module = GetModuleHandleW(null());
            let class_name = wide("PerdeMainWindow");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: module,
                hIcon: crate::tray::large_icon(),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: CreateSolidBrush(COLOR_BG),
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: crate::tray::small_icon(),
            };
            RegisterClassExW(&raw const wc);

            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let mut frame = RECT {
                left: 0,
                top: 0,
                right: WINDOW_WIDTH,
                bottom: WINDOW_HEIGHT,
            };
            AdjustWindowRect(&raw mut frame, style, 0);
            let title = wide(text::APP_NAME);
            let default_pos: i32 = 0x8000_0000u32 as i32;
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                title.as_ptr(),
                style,
                default_pos,
                default_pos,
                frame.right - frame.left,
                frame.bottom - frame.top,
                null_mut(),
                null_mut(),
                module,
                null_mut(),
            );
            if hwnd.is_null() {
                return;
            }
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                20,
                std::ptr::addr_of!(dark).cast::<c_void>(),
                size_of::<i32>() as u32,
            );

            let fonts = Fonts::create();
            let edit_url = create_edit(module, hwnd, EDIT_URL_Y, false, fonts.body);
            let edit_token = create_edit(module, hwnd, EDIT_TOKEN_Y, true, fonts.body);
            let tray = Tray::new(hwnd, tooltip);
            UI.with(|cell| {
                *cell.borrow_mut() = Some(Ui {
                    app,
                    screen: Screen::Main,
                    error: None,
                    edit_url,
                    edit_token,
                    tray,
                    hwnd,
                    tooltip,
                    fonts,
                    check_kill: config_default_kill,
                    check_auto: config_default_auto,
                    instance: Some(instance),
                    panel: None,
                    plain: false,
                    crashes: 0,
                    polls: 0,
                    told: (0, 0),
                });
            });
            crate::autostart::set_execution_enabled(true);
            crate::killswitch::set_execution_enabled(true);
            crate::watchdog::set_execution_enabled(true);
            // A copy outside Program Files can no longer start by itself: say so once.
            let autostart_lost = crate::autostart::drop_unsafe_task()
                && !std::env::current_exe().is_ok_and(|exe| crate::autostart::may_start(&exe));
            let tray_missing = with_ui(|ui| {
                ui.app.start(!offline);
                refresh_tray(ui);
                ui.tray.as_ref().is_none_or(|tray| !tray.shown())
            })
            .unwrap_or(true);
            // The watchdog runs and the filters are set: a predecessor may leave.
            crate::handover::announce_ready();
            // Explorer runs without administrator rights; let its broadcast through.
            ChangeWindowMessageFilterEx(hwnd, taskbar_created(), MSGFLT_ALLOW, null_mut());
            SetTimer(hwnd, TIMER_POLL, 100, None);
            // Without a tray icon a hidden window could never be reached again.
            if !in_tray || tray_missing {
                show_perde(hwnd);
                UpdateWindow(hwnd);
            }
            if autostart_lost {
                show_error(text::ERROR_STARTUP_MOVED);
            }

            let mut msg: MSG = zeroed();
            while GetMessageW(&raw mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&raw const msg);
                DispatchMessageW(&raw const msg);
            }
        }
        // Wait until all nested callbacks have returned before taking ownership.
        if let Some(ui) = take_ui()
            && !finish(ui)
        {
            show_error(text::ERROR_POLICY);
        }
    }
}

#[cfg(windows)]
pub use platform::*;
