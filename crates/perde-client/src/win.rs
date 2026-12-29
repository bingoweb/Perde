//! Minimal Win32 tray and window shell for the F0 walking skeleton (docs/DESIGN.md).

use crate::text;
use crate::{BUTTON_HEIGHT, MARGIN, WINDOW_HEIGHT, WINDOW_WIDTH};
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush,
    DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW,
    Ellipse, EndPaint, FF_SWISS, FillRect, HBRUSH, HDC, HFONT, OUT_DEFAULT_PRECIS, PAINTSTRUCT,
    RoundRect, SelectObject, SetBkMode, SetTextColor, TRANSPARENT, UpdateWindow,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRect, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    DestroyWindow, DispatchMessageW, GetClientRect, GetCursorPos, GetMessageW, IDC_ARROW,
    IDI_APPLICATION, LoadCursorW, LoadIconW, MF_SEPARATOR, MF_STRING, MSG, PostQuitMessage,
    RegisterClassExW, SW_HIDE, SW_SHOW, SetForegroundWindow, ShowWindow, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP, WM_CLOSE, WM_DESTROY,
    WM_ERASEBKGND, WM_LBUTTONUP, WM_PAINT, WM_RBUTTONUP, WNDCLASSEXW, WS_CAPTION, WS_MINIMIZEBOX,
    WS_OVERLAPPED, WS_SYSMENU,
};

const TRAY_ID: u32 = 1;
const TRAY_CALLBACK: u32 = WM_APP + 1;
const MENU_SHOW: usize = 1;
const MENU_EXIT: usize = 3;

const COLOR_BG: u32 = 0x0017_1412;
const COLOR_TEXT: u32 = 0x00ED_EAE8;
const COLOR_MUTED: u32 = 0x009E_948B;
const COLOR_ACCENT: u32 = 0x00F6_823B;
const COLOR_WHITE: u32 = 0x00FF_FFFF;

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

unsafe fn fill(hdc: HDC, rect: &RECT, color: u32) {
    unsafe {
        let brush: HBRUSH = CreateSolidBrush(color);
        FillRect(hdc, rect, brush);
        DeleteObject(brush);
    }
}

unsafe fn draw_label(hdc: HDC, rect: &RECT, value: &str, color: u32, font: HFONT, flags: u32) {
    let wide_value = wide(value);
    unsafe {
        let old_font = SelectObject(hdc, font);
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, color);
        let mut target = *rect;
        DrawTextW(hdc, wide_value.as_ptr(), -1, &raw mut target, flags);
        SelectObject(hdc, old_font);
    }
}

unsafe fn paint(hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = zeroed();
        let hdc = BeginPaint(hwnd, &raw mut ps);
        let mut rc: RECT = zeroed();
        GetClientRect(hwnd, &raw mut rc);
        fill(hdc, &rc, COLOR_BG);

        let title = make_font(-22, 600, "Segoe UI Variable Display");
        let mut title_rect = RECT {
            left: MARGIN,
            top: 20,
            right: rc.right - MARGIN,
            bottom: 52,
        };
        let title_w = wide(text::APP_NAME);
        let old_font = SelectObject(hdc, title);
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, COLOR_TEXT);
        DrawTextW(
            hdc,
            title_w.as_ptr(),
            -1,
            &raw mut title_rect,
            DT_SINGLELINE,
        );
        SelectObject(hdc, old_font);
        DeleteObject(title);

        let body = make_font(-14, 400, "Segoe UI Variable Text");
        let old_font = SelectObject(hdc, body);
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, COLOR_MUTED);
        let status_w = wide(text::STATUS_DISCONNECTED);
        let mut status_rect = RECT {
            left: MARGIN + 16,
            top: 58,
            right: rc.right - MARGIN,
            bottom: 78,
        };
        DrawTextW(
            hdc,
            status_w.as_ptr(),
            -1,
            &raw mut status_rect,
            DT_SINGLELINE | DT_VCENTER,
        );
        SelectObject(hdc, old_font);

        let dot = CreateSolidBrush(COLOR_MUTED);
        let old_brush = SelectObject(hdc, dot);
        Ellipse(hdc, MARGIN, 62, MARGIN + 8, 70);
        SelectObject(hdc, old_brush);
        DeleteObject(dot);

        let button_top = rc.bottom - MARGIN - BUTTON_HEIGHT;
        let button_rect = RECT {
            left: MARGIN,
            top: button_top,
            right: rc.right - MARGIN,
            bottom: button_top + BUTTON_HEIGHT,
        };
        let button = CreateSolidBrush(COLOR_ACCENT);
        let old_brush = SelectObject(hdc, button);
        RoundRect(
            hdc,
            button_rect.left,
            button_rect.top,
            button_rect.right,
            button_rect.bottom,
            16,
            16,
        );
        SelectObject(hdc, old_brush);
        DeleteObject(button);

        let bold = make_font(-14, 600, "Segoe UI Variable Text");
        draw_label(
            hdc,
            &button_rect,
            text::BUTTON_CONNECT,
            COLOR_WHITE,
            bold,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        DeleteObject(bold);
        DeleteObject(body);
        EndPaint(hwnd, &raw const ps);
    }
}

unsafe fn add_tray(hwnd: HWND) {
    unsafe {
        let mut nid: NOTIFYICONDATAW = zeroed();
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_ID;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = TRAY_CALLBACK;
        nid.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
        for (slot, unit) in nid.szTip.iter_mut().zip(wide(text::APP_NAME).iter()) {
            *slot = *unit;
        }
        Shell_NotifyIconW(NIM_ADD, &raw const nid);
    }
}

unsafe fn remove_tray(hwnd: HWND) {
    unsafe {
        let mut nid: NOTIFYICONDATAW = zeroed();
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_ID;
        Shell_NotifyIconW(NIM_DELETE, &raw const nid);
    }
}

unsafe fn show_menu(hwnd: HWND) {
    unsafe {
        let menu = CreatePopupMenu();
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
            MENU_SHOW => {
                ShowWindow(hwnd, SW_SHOW);
            }
            MENU_EXIT => {
                DestroyWindow(hwnd);
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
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
        WM_CLOSE => {
            unsafe {
                ShowWindow(hwnd, SW_HIDE);
            }
            0
        }
        WM_DESTROY => {
            unsafe {
                remove_tray(hwnd);
                PostQuitMessage(0);
            }
            0
        }
        TRAY_CALLBACK => {
            match (lparam & 0xFFFF) as u32 {
                WM_LBUTTONUP => unsafe {
                    ShowWindow(hwnd, SW_SHOW);
                },
                WM_RBUTTONUP => unsafe {
                    show_menu(hwnd);
                },
                _ => {}
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

pub fn run() {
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
        add_tray(hwnd);
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);

        let mut msg: MSG = zeroed();
        while GetMessageW(&raw mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }
}
