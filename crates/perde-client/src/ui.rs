//! Win32 window: main screen (title, status dot, primary button, Ayarlar)
//! and the settings screen, drawn with the colours and sizes of docs/DESIGN.md.

#[cfg(windows)]
mod platform {

    use crate::app::App;
    use crate::config::{Config, config_path, load_from, save_to, validate};
    use crate::model::ConnectionState;
    use crate::text;
    use crate::tray::{TIMER_POLL, TRAY_CALLBACK, Tray};
    use crate::{BUTTON_HEIGHT, MARGIN, WINDOW_HEIGHT, WINDOW_WIDTH};
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};
    use std::sync::LazyLock;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush,
        DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_END_ELLIPSIS, DT_RIGHT, DT_SINGLELINE,
        DT_VCENTER, DeleteObject, DrawTextW, Ellipse, EndPaint, FF_SWISS, FillRect, HBRUSH, HDC,
        HFONT, InvalidateRect, OUT_DEFAULT_PRECIS, PAINTSTRUCT, RoundRect, SelectObject,
        SetBkColor, SetBkMode, SetTextColor, TRANSPARENT, UpdateWindow,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRect, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
        DestroyMenu, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL, ES_LEFT, ES_PASSWORD,
        GetClientRect, GetCursorPos, GetMessageW, GetWindowTextW, IDC_ARROW, IDI_APPLICATION,
        LoadCursorW, LoadIconW, MF_SEPARATOR, MF_STRING, MSG, PostQuitMessage, RegisterClassExW,
        SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SendMessageW,
        SetForegroundWindow, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow, TPM_NONOTIFY,
        TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_CLOSE,
        WM_CTLCOLOREDIT, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_PAINT,
        WM_RBUTTONUP, WM_SETFONT, WM_TIMER, WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD,
        WS_EX_CLIENTEDGE, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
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
        config_path: PathBuf,
        tray: Option<Tray>,
        hwnd: HWND,
        visible: bool,
        tooltip: &'static str,
        fonts: Fonts,
        check_kill: bool,
        check_auto: bool,
    }

    thread_local! {
        static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
    }

    fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        UI.with(|cell| cell.borrow_mut().as_mut().map(f))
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

    unsafe fn paint_main(hdc: HDC, rc: &RECT, state: ConnectionState, detail: &str, fonts: &Fonts) {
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
                    detail,
                    COLOR_MUTED,
                    fonts.small,
                    DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
                );
            }

            let button = primary_rect(rc);
            draw_button(hdc, &button, state.button_label(), true, fonts.bold);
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
                    let detail = ui.app.detail_line();
                    paint_main(hdc, &rc, ui.app.state(), &detail, &ui.fonts);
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
                };
                let previous = ui.app.config();
                let was_enabled = previous.auto_start && !previous.server_url.is_empty();
                if crate::autostart::reconcile(config.auto_start).is_err() {
                    ui.error = Some(text::ERROR_STARTUP);
                    invalidate(ui.hwnd);
                    return;
                }
                if save_to(&ui.config_path, &config).is_err() {
                    ui.error = Some(if crate::autostart::reconcile(was_enabled).is_ok() {
                        text::ERROR_SAVE
                    } else {
                        text::ERROR_STARTUP
                    });
                    invalidate(ui.hwnd);
                    return;
                }
                ui.app.update_config(config);
                close_settings(ui);
            }
        }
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
                        if ui.app.state() != ConnectionState::Connecting {
                            ui.app.toggle();
                            refresh_tray(ui);
                            invalidate(ui.hwnd);
                        }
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

    fn toggle_window(ui: &mut Ui) {
        if ui.visible {
            unsafe {
                ShowWindow(ui.hwnd, SW_HIDE);
            }
            ui.visible = false;
        } else {
            unsafe {
                ShowWindow(ui.hwnd, SW_SHOW);
                SetForegroundWindow(ui.hwnd);
            }
            ui.visible = true;
        }
    }

    fn show_menu(ui: &mut Ui) {
        unsafe {
            let menu = CreatePopupMenu();
            let show = wide(text::TRAY_SHOW);
            let exit = wide(text::TRAY_EXIT);
            AppendMenuW(menu, MF_STRING, MENU_SHOW, show.as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, MENU_EXIT, exit.as_ptr());
            let mut pt = zeroed();
            GetCursorPos(&raw mut pt);
            SetForegroundWindow(ui.hwnd);
            let command = TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                pt.x,
                pt.y,
                0,
                ui.hwnd,
                null(),
            );
            DestroyMenu(menu);
            match command as usize {
                MENU_SHOW => {
                    ShowWindow(ui.hwnd, SW_SHOW);
                    SetForegroundWindow(ui.hwnd);
                    ui.visible = true;
                }
                MENU_EXIT => {
                    DestroyWindow(ui.hwnd);
                }
                _ => {}
            }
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
                    let changed = with_ui(|ui| {
                        if ui.app.poll() {
                            refresh_tray(ui);
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                    if changed {
                        invalidate(hwnd);
                    }
                }
                0
            }
            TRAY_CALLBACK => {
                match (lparam & 0xFFFF) as u32 {
                    WM_LBUTTONUP => {
                        with_ui(toggle_window);
                    }
                    WM_RBUTTONUP => {
                        with_ui(show_menu);
                    }
                    _ => {}
                }
                0
            }
            WM_CLOSE => {
                unsafe {
                    ShowWindow(hwnd, SW_HIDE);
                }
                with_ui(|ui| {
                    ui.visible = false;
                });
                0
            }
            WM_DESTROY => {
                with_ui(|ui| {
                    if let Some(mut tray) = ui.tray.take() {
                        tray.remove();
                    }
                    if !ui.app.shutdown() {
                        unsafe {
                            windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
                                std::ptr::null_mut(),
                                wide(text::ERROR_POLICY).as_ptr(),
                                wide(text::APP_NAME).as_ptr(),
                                0x10,
                            );
                        }
                    }
                    ui.fonts.destroy();
                });
                unsafe {
                    PostQuitMessage(0);
                }
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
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

    /// Start the desktop application and block until it exits.
    pub fn run() {
        if let Ok(exe) = std::env::current_exe()
            && crate::update::apply_pending_update(&crate::update::update_dir(), &exe).is_err()
        {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
                    std::ptr::null_mut(),
                    wide(crate::text::ERROR_UPDATE).as_ptr(),
                    wide(text::APP_NAME).as_ptr(),
                    0x10,
                );
            }
        }
        let path = config_path();
        let config = load_from(&path);
        let config_default_kill = config.kill_switch;
        let config_default_auto = config.auto_start;
        let app = App::new(config);
        let tooltip = app.state().tooltip();
        unsafe {
            let instance = GetModuleHandleW(null());
            let class_name = wide("PerdeMainWindow");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: LoadIconW(null_mut(), IDI_APPLICATION),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: CreateSolidBrush(COLOR_BG),
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: LoadIconW(null_mut(), IDI_APPLICATION),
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
                instance,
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
            let edit_url = create_edit(instance, hwnd, EDIT_URL_Y, false, fonts.body);
            let edit_token = create_edit(instance, hwnd, EDIT_TOKEN_Y, true, fonts.body);
            let tray = Tray::new(hwnd, tooltip);
            UI.with(|cell| {
                *cell.borrow_mut() = Some(Ui {
                    app,
                    screen: Screen::Main,
                    error: None,
                    edit_url,
                    edit_token,
                    config_path: path,
                    tray,
                    hwnd,
                    visible: true,
                    tooltip,
                    fonts,
                    check_kill: config_default_kill,
                    check_auto: config_default_auto,
                });
            });
            crate::autostart::set_execution_enabled(true);
            crate::killswitch::set_execution_enabled(true);
            crate::watchdog::set_execution_enabled(true);
            with_ui(|ui| {
                ui.app.start();
                refresh_tray(ui);
            });
            SetTimer(hwnd, TIMER_POLL, 100, None);
            ShowWindow(hwnd, SW_SHOW);
            UpdateWindow(hwnd);

            let mut msg: MSG = zeroed();
            while GetMessageW(&raw mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&raw const msg);
                DispatchMessageW(&raw const msg);
            }
        }
    }
}

#[cfg(windows)]
pub use platform::*;
