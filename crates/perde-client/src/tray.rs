//! Program icon and notification-area integration.

#[cfg(windows)]
mod platform {

    use std::mem::{size_of, zeroed};
    use std::ptr::null;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY,
        NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DestroyIcon, GetSystemMetrics, HICON, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, SM_CXICON,
        SM_CXSMICON, SYSTEM_METRICS_INDEX, WM_APP,
    };

    /// Message posted to the window for tray mouse events.
    pub const TRAY_CALLBACK: u32 = WM_APP + 1;
    /// Timer id used by the UI thread to poll the tunnel state.
    pub const TIMER_POLL: usize = 1;
    /// Tray icon id inside the notification area.
    pub const TRAY_ID: u32 = 1;

    /// Id of the program icon (build.rs).
    const ICON_ID: usize = 1;

    /// The program icon in the size Windows uses for windows or for the tray.
    fn load_icon(size: SYSTEM_METRICS_INDEX) -> HICON {
        // SAFETY: a resource id takes the place of the name pointer.
        unsafe {
            let size = GetSystemMetrics(size);
            LoadImageW(
                GetModuleHandleW(null()),
                std::ptr::without_provenance(ICON_ID),
                IMAGE_ICON,
                size,
                size,
                LR_DEFAULTCOLOR,
            )
        }
    }

    /// Large icon for the window and the task switcher.
    #[must_use]
    pub fn large_icon() -> HICON {
        load_icon(SM_CXICON)
    }

    /// Small icon for the title bar and the notification area.
    #[must_use]
    pub fn small_icon() -> HICON {
        load_icon(SM_CXSMICON)
    }

    /// Notification-area icon bound to the main window.
    pub struct Tray {
        hwnd: HWND,
        icon: HICON,
        added: bool,
    }

    impl Tray {
        /// Load the icon and add it to the notification area.
        pub fn new(hwnd: HWND, tooltip: &str) -> Option<Self> {
            let icon = small_icon();
            if icon.is_null() {
                return None;
            }
            let mut tray = Self {
                hwnd,
                icon,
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
            nid.hIcon = self.icon;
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

        /// False when Windows did not take the icon.
        #[must_use]
        pub fn shown(&self) -> bool {
            self.added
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

        /// Show a notice beside the clock.
        pub fn notify(&self, title: &str, text: &str) {
            if !self.added {
                return;
            }
            let mut nid = self.notify_data("");
            nid.uFlags = NIF_INFO;
            nid.dwInfoFlags = NIIF_WARNING;
            // The last unit stays the zero at the end.
            for (slot, unit) in nid.szInfoTitle[..63].iter_mut().zip(title.encode_utf16()) {
                *slot = unit;
            }
            for (slot, unit) in nid.szInfo[..255].iter_mut().zip(text.encode_utf16()) {
                *slot = unit;
            }
            unsafe {
                Shell_NotifyIconW(NIM_MODIFY, &raw const nid);
            }
        }

        /// Remove the icon from the notification area and destroy its handle.
        pub fn remove(&mut self) {
            if self.added {
                let nid = self.notify_data("");
                unsafe {
                    Shell_NotifyIconW(NIM_DELETE, &raw const nid);
                }
                self.added = false;
            }
            // SAFETY: loaded by this value and destroyed once.
            unsafe {
                DestroyIcon(self.icon);
            }
        }
    }
}

#[cfg(windows)]
pub use platform::*;
