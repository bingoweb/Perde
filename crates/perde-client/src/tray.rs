//! Tray icon: runtime-drawn curtain mark and notification-area integration.

#[cfg(windows)]
mod platform {

    use std::mem::{size_of, zeroed};
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
        DeleteObject, GetDC, HBITMAP, HDC, ReleaseDC,
    };
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
        Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateIconIndirect, DestroyIcon, HICON, ICONINFO, WM_APP,
    };

    /// Message posted to the window for tray mouse events.
    pub const TRAY_CALLBACK: u32 = WM_APP + 1;
    /// Timer id used by the UI thread to poll the tunnel state.
    pub const TIMER_POLL: usize = 1;
    /// Tray icon id inside the notification area.
    pub const TRAY_ID: u32 = 1;

    const BG: u32 = 0x0017_1412;
    const ACCENT: u32 = 0x00F6_823B;

    /// Large (32 px) and small (16 px) tray/window icons drawn at runtime.
    pub struct TrayIcons {
        pub large: HICON,
        pub small: HICON,
    }

    impl TrayIcons {
        /// Draw the curtain mark: two accent panels on a dark square.
        pub fn create() -> Option<Self> {
            Some(Self {
                large: draw_curtain(32)?,
                small: draw_curtain(16)?,
            })
        }

        /// Destroy both icon handles.
        pub fn destroy(&self) {
            unsafe {
                DestroyIcon(self.large);
                DestroyIcon(self.small);
            }
        }
    }

    fn draw_curtain(size: i32) -> Option<HICON> {
        let width = usize::try_from(size).ok()?;
        let mut bmi: BITMAPINFO = unsafe { zeroed() };
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let mut bits: *mut core::ffi::c_void = null_mut();
        let hdc: HDC = unsafe { GetDC(null_mut()) };
        if hdc.is_null() {
            return None;
        }
        let color: HBITMAP = unsafe {
            CreateDIBSection(
                hdc,
                &raw const bmi,
                DIB_RGB_COLORS,
                &raw mut bits,
                null_mut(),
                0,
            )
        };
        unsafe {
            ReleaseDC(null_mut(), hdc);
        }
        if color.is_null() || bits.is_null() {
            return None;
        }
        let pixels = unsafe { std::slice::from_raw_parts_mut(bits.cast::<u32>(), width * width) };
        let panel_left = (size / 4) as usize;
        let panel_right = (size * 3 / 4) as usize;
        let gap_center = (size / 2) as usize;
        let gap = (size / 8).max(1) as usize;
        for y in 0..width {
            for x in 0..width {
                let inset = y >= panel_left && y < panel_right;
                let in_left = inset && x >= panel_left && x < gap_center.saturating_sub(gap);
                let in_right = inset && x >= gap_center + gap && x < panel_right;
                pixels[y * width + x] = if in_left || in_right { ACCENT } else { BG };
            }
        }
        let mask_stride = width.div_ceil(16) * 2;
        let mask_bytes = vec![0u8; mask_stride * width];
        let mask: HBITMAP = unsafe { CreateBitmap(size, size, 1, 1, mask_bytes.as_ptr().cast()) };
        if mask.is_null() {
            unsafe { DeleteObject(color) };
            return None;
        }
        let info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = unsafe { CreateIconIndirect(&raw const info) };
        unsafe {
            DeleteObject(color);
            DeleteObject(mask);
        }
        if icon.is_null() { None } else { Some(icon) }
    }

    /// Notification-area icon bound to the main window.
    pub struct Tray {
        hwnd: HWND,
        icons: TrayIcons,
        added: bool,
    }

    impl Tray {
        /// Create the tray icons and add the icon to the notification area.
        pub fn new(hwnd: HWND, tooltip: &str) -> Option<Self> {
            let icons = TrayIcons::create()?;
            let mut tray = Self {
                hwnd,
                icons,
                added: false,
            };
            tray.add(tooltip);
            Some(tray)
        }

        fn notify_data(&self, tooltip: &str) -> NOTIFYICONDATAW {
            let mut nid: NOTIFYICONDATAW = unsafe { zeroed() };
            nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = self.hwnd;
            nid.uID = TRAY_ID;
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = TRAY_CALLBACK;
            nid.hIcon = self.icons.small;
            for (slot, unit) in nid.szTip.iter_mut().zip(tooltip.encode_utf16()) {
                *slot = unit;
            }
            nid
        }

        /// Add the icon to the notification area.
        pub fn add(&mut self, tooltip: &str) {
            let nid = self.notify_data(tooltip);
            let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &raw const nid) };
            self.added = ok != 0;
        }

        /// Update the tooltip text.
        pub fn set_tooltip(&self, tooltip: &str) {
            if !self.added {
                return;
            }
            let nid = self.notify_data(tooltip);
            unsafe {
                Shell_NotifyIconW(NIM_MODIFY, &raw const nid);
            }
        }

        /// Remove the icon from the notification area and destroy its handles.
        pub fn remove(&mut self) {
            if self.added {
                let nid = self.notify_data("");
                unsafe {
                    Shell_NotifyIconW(NIM_DELETE, &raw const nid);
                }
                self.added = false;
            }
            self.icons.destroy();
        }
    }
}

#[cfg(windows)]
pub use platform::*;
