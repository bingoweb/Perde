//! The screen: a window that shows the pages in `screen/` with WebView2, in a process
//! without administrator rights (docs/adr/0015). It holds no state of its own. What it
//! shows comes over the pipe of `panel.rs`, and what the user clicks goes back there.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Address of the pages. The name cannot exist on the internet (RFC 2606).
pub const ORIGIN: &str = "https://perde.invalid/";

/// The clouds of the last hours over the whole earth, renewed every three hours from
/// satellite images (EUMETSAT, prepared by clouds.matteason.co.uk, CC0).
pub const CLOUDS_URL: &str = "https://clouds.matteason.co.uk/images/4096x2048/clouds.jpg";
pub const CLOUDS_RENEWED: Duration = Duration::from_hours(3);
/// Older clouds are no longer those of today and are not shown.
pub const CLOUDS_OLD: Duration = Duration::from_hours(12);
pub const CLOUDS_MAX: u64 = 8 * 1024 * 1024;

/// A file of the page and its type.
pub fn asset(path: &str) -> Option<(&'static [u8], &'static str)> {
    macro_rules! file {
        ($name:literal, $kind:literal) => {
            (
                include_bytes!(concat!("../screen/", $name)).as_slice(),
                $kind,
            )
        };
    }
    Some(match path {
        "" => file!("index.html", "text/html; charset=utf-8"),
        "screen.css" => file!("screen.css", "text/css; charset=utf-8"),
        "screen.js" => file!("screen.js", "text/javascript; charset=utf-8"),
        "beat.js" => file!("beat.js", "text/javascript; charset=utf-8"),
        "colours.js" => file!("colours.js", "text/javascript; charset=utf-8"),
        "globe.js" => file!("globe.js", "text/javascript; charset=utf-8"),
        "map.js" => file!("map.js", "text/javascript; charset=utf-8"),
        "sides.js" => file!("sides.js", "text/javascript; charset=utf-8"),
        "earth.js" => file!("earth.js", "text/javascript; charset=utf-8"),
        "texts.js" => file!("texts.js", "text/javascript; charset=utf-8"),
        "three.module.min.js" => file!("three.module.min.js", "text/javascript; charset=utf-8"),
        "borders.bin" => file!("borders.bin", "application/octet-stream"),
        "world.bin" => file!("world.bin", "application/octet-stream"),
        "world.webp" => file!("world.webp", "image/webp"),
        "ground.webp" => file!("ground.webp", "image/webp"),
        "lights.webp" => file!("lights.webp", "image/webp"),
        "day.jpg" => file!("day.jpg", "image/jpeg"),
        "maps.webp" => file!("maps.webp", "image/webp"),
        "plex.woff2" => file!("plex.woff2", "font/woff2"),
        "plex-medium.woff2" => file!("plex-medium.woff2", "font/woff2"),
        "plex-condensed.woff2" => file!("plex-condensed.woff2", "font/woff2"),
        _ => return None,
    })
}

/// Path of a file of the page; None for every other address.
pub fn page_path(url: &str) -> Option<&str> {
    let path = url.strip_prefix(ORIGIN)?;
    Some(path.split(['?', '#']).next().unwrap_or(path))
}

/// The one address that a click on the page opens, in the browser of the user: the source
/// of the places on the map wants to be named with a link.
pub const CREDIT: &str = "https://db-ip.com/";

/// The page loads nothing but its own files.
pub fn headers(kind: &str) -> String {
    format!(
        "Content-Type: {kind}\r\n\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; \
         style-src-attr 'unsafe-inline'; img-src 'self' blob:; font-src 'self'; \
         connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    )
}

/// A whole JPEG, not the page of an error or half a download.
pub fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.len() > 10_000 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]) && bytes.ends_with(&[0xFF, 0xD9])
}

pub fn file_age(path: &std::path::Path) -> Option<Duration> {
    let changed = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(changed.elapsed().unwrap_or_default())
}

/// The message that there are clouds to show, with the hour they are from.
pub fn clouds_message(path: &std::path::Path) -> Option<String> {
    let age = file_age(path)?;
    (age < CLOUDS_OLD).then(|| {
        let at = crate::history::unix_now().saturating_sub(age.as_secs());
        format!(r#"{{"t":"clouds","at":{at}}}"#)
    })
}

pub fn fetch_clouds(path: &std::path::Path) -> Result<(), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_mins(1)))
        .build()
        .into();
    let mut response = agent.get(CLOUDS_URL).call().map_err(|e| e.to_string())?;
    let bytes = response
        .body_mut()
        .with_config()
        .limit(CLOUDS_MAX)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    if !is_jpeg(&bytes) {
        return Err("not an image".to_owned());
    }
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&temp, path).map_err(|e| e.to_string())
}

/// Keep the clouds of today, as long as Perde protects: without it the service would
/// see the address of the user.
pub fn keep_clouds(path: &std::path::Path, protected: &Arc<AtomicBool>, tell: &impl Fn(String)) {
    let mut pause = Duration::ZERO;
    loop {
        std::thread::sleep(pause);
        pause = Duration::from_secs(5);
        if !protected.load(Ordering::Relaxed) {
            continue;
        }
        if file_age(path).is_none_or(|age| age >= CLOUDS_RENEWED) {
            if fetch_clouds(path).is_err() {
                pause = Duration::from_mins(5);
                continue;
            }
            if let Some(message) = clouds_message(path) {
                tell(message);
            }
        }
        pause = Duration::from_mins(5);
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::windows::named_pipe::ClientOptions;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{
        CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
        CreateCoreWebView2EnvironmentCompletedHandler, NavigationStartingEventHandler,
        NewWindowRequestedEventHandler, PermissionRequestedEventHandler, ProcessFailedEventHandler,
        WebMessageReceivedEventHandler, WebResourceRequestedEventHandler, take_pwstr,
    };
    use windows_com::Win32::Foundation::{E_POINTER, HWND as ComHwnd, RECT as ComRect};
    use windows_com::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    use windows_com::Win32::UI::Shell::SHCreateMemStream;
    use windows_com::core::{HSTRING, Interface, PWSTR};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    use windows_sys::Win32::Graphics::Gdi::{
        CreateSolidBrush, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::{
        AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem,
        GetDpiForWindow, SetProcessDpiAwarenessContext,
    };
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetCursorPos,
        GetForegroundWindow, GetMessageW, IDC_ARROW, IsIconic, LoadCursorW, MINMAXINFO, MSG,
        PostMessageW, PostQuitMessage, RegisterClassExW, SIZE_MINIMIZED, SW_RESTORE, SW_SHOW,
        SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindow,
        TranslateMessage, WM_APP, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_GETMINMAXINFO, WM_MOVE,
        WM_SETFOCUS, WM_SIZE, WNDCLASSEXW, WS_CLIPCHILDREN, WS_OVERLAPPEDWINDOW,
    };

    /// A message for the page waits behind `lparam`.
    const FOR_PAGE: u32 = WM_APP + 1;
    const COME_FORWARD: u32 = WM_APP + 2;

    /// Size of the page in logical pixels, and the smallest one.
    const WIDTH: i32 = 1180;
    const HEIGHT: i32 = 752;
    const MIN_WIDTH: i32 = 460;
    const MIN_HEIGHT: i32 = 560;
    /// Ground of the page, also seen before it is there (0x00BBGGRR).
    const GROUND: u32 = 0x0014_0D08;
    const CAPTION_TEXT: u32 = 0x00A1_907F;

    /// Exit codes: the program falls back to its plain window on the first.
    const NO_WEBVIEW: i32 = 2;
    const BROWSER_GONE: i32 = 3;

    /// The pages are files of this program: the browser part gets no way to the network
    /// and none of the services that would use it.
    const BROWSER_ARGUMENTS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
         --disable-background-networking --disable-component-update --disable-domain-reliability \
         --no-proxy-server --host-resolver-rules=\"MAP * ~NOTFOUND\"";

    thread_local! {
        static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
    }

    #[derive(Clone)]
    struct View {
        controller: ICoreWebView2Controller,
        page: ICoreWebView2,
    }

    fn view() -> Option<View> {
        VIEW.with_borrow(Clone::clone)
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// The window handle as other threads may use it.
    #[derive(Clone, Copy)]
    struct Window(isize);

    impl Window {
        fn post(self, message: u32) {
            // SAFETY: a closed window only makes the call fail.
            unsafe { PostMessageW(self.0 as HWND, message, 0, 0) };
        }

        fn tell(self, text: String) {
            let text = Box::into_raw(Box::new(text));
            // SAFETY: the window takes the box back; if it is gone, that happens here.
            unsafe {
                if PostMessageW(self.0 as HWND, FOR_PAGE, 0, text as LPARAM) == 0 {
                    drop(Box::from_raw(text));
                }
            }
        }
    }

    /// Carry lines between the program and the page until the program is gone.
    fn carry(
        pipe: &str,
        window: Window,
        protected: &AtomicBool,
        mut clicks: tokio::sync::mpsc::UnboundedReceiver<String>,
    ) {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return window.post(WM_CLOSE);
        };
        runtime.block_on(async {
            let Ok(client) = ClientOptions::new().open(pipe) else {
                return;
            };
            let (reader, mut writer) = tokio::io::split(client);
            let mut lines = BufReader::new(reader).lines();
            loop {
                tokio::select! {
                    line = lines.next_line() => {
                        let Ok(Some(line)) = line else { return };
                        if line == r#"{"t":"show"}"# {
                            window.post(COME_FORWARD);
                            continue;
                        }
                        if line.contains(r#""t":"live""#) {
                            let on = line.contains(r#""state":"on""#);
                            protected.store(on, Ordering::Relaxed);
                        }
                        window.tell(line);
                    }
                    click = clicks.recv() => {
                        let Some(mut click) = click else { return };
                        click.push('\n');
                        if writer.write_all(click.as_bytes()).await.is_err() { return }
                    }
                }
            }
        });
        window.post(WM_CLOSE);
    }

    /// Folder of the browser part and of the clouds.
    fn data_dir() -> PathBuf {
        std::env::var_os("LOCALAPPDATA")
            .map_or_else(std::env::temp_dir, PathBuf::from)
            .join("Perde")
            .join("ekran")
    }

    /// Run the screen until the user or the program closes it; returns the exit code.
    #[must_use]
    pub fn run(pipe: &str) -> i32 {
        let folder = data_dir();
        if std::fs::create_dir_all(&folder).is_err() {
            return NO_WEBVIEW;
        }
        // SAFETY: first calls of this process; no pointers.
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
                return NO_WEBVIEW;
            }
        }
        let Some(hwnd) = create_window() else {
            return NO_WEBVIEW;
        };
        let window = Window(hwnd as isize);
        let clouds = folder.join("bulut.jpg");
        let (click, clicks) = tokio::sync::mpsc::unbounded_channel();
        if start_browser(hwnd, &folder, clouds.clone(), click).is_err() {
            return NO_WEBVIEW;
        }
        let protected = Arc::new(AtomicBool::new(false));
        {
            let (pipe, protected) = (pipe.to_owned(), Arc::clone(&protected));
            std::thread::spawn(move || carry(&pipe, window, &protected, clicks));
        }
        std::thread::spawn(move || keep_clouds(&clouds, &protected, &|text| window.tell(text)));
        // SAFETY: an ordinary message loop on the thread that made the window.
        unsafe {
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            let mut msg: MSG = zeroed();
            while GetMessageW(&raw mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&raw const msg);
                DispatchMessageW(&raw const msg);
            }
            i32::try_from(msg.wParam).unwrap_or_default()
        }
    }

    fn create_window() -> Option<HWND> {
        // SAFETY: every string and structure outlives its call.
        unsafe {
            let module = GetModuleHandleW(null());
            let class = wide("PerdeScreen");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: module,
                hIcon: crate::tray::large_icon(),
                hIconSm: crate::tray::small_icon(),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: CreateSolidBrush(GROUND),
                lpszClassName: class.as_ptr(),
                ..zeroed()
            };
            RegisterClassExW(&raw const wc);
            let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
            let place = place(style);
            let title = wide(crate::text::APP_NAME);
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                style,
                place.left,
                place.top,
                place.right - place.left,
                place.bottom - place.top,
                null_mut(),
                null_mut(),
                module,
                null_mut(),
            );
            if hwnd.is_null() {
                return None;
            }
            // Dark frame, and a title bar in the colour of the page.
            for (attribute, value) in [(20, 1u32), (35, GROUND), (36, CAPTION_TEXT)] {
                DwmSetWindowAttribute(
                    hwnd,
                    attribute,
                    (&raw const value).cast::<c_void>(),
                    size_of::<u32>() as u32,
                );
            }
            Some(hwnd)
        }
    }

    /// The middle of the monitor the user works on, never larger than it.
    unsafe fn place(style: u32) -> RECT {
        // SAFETY: the structures live on this stack frame.
        unsafe {
            let dpi = GetDpiForSystem();
            let mut frame = RECT {
                left: 0,
                top: 0,
                right: scale(WIDTH, dpi),
                bottom: scale(HEIGHT, dpi),
            };
            AdjustWindowRectExForDpi(&raw mut frame, style, 0, 0, dpi);
            let mut point = zeroed();
            GetCursorPos(&raw mut point);
            let mut monitor: MONITORINFO = zeroed();
            monitor.cbSize = size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(
                MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST),
                &raw mut monitor,
            );
            let work = monitor.rcWork;
            let width = (frame.right - frame.left).min(work.right - work.left);
            let height = (frame.bottom - frame.top).min(work.bottom - work.top);
            let left = work.left + (work.right - work.left - width) / 2;
            let top = work.top + (work.bottom - work.top - height) / 2;
            RECT {
                left,
                top,
                right: left + width,
                bottom: top + height,
            }
        }
    }

    fn scale(value: i32, dpi: u32) -> i32 {
        value * i32::try_from(dpi).unwrap_or(96) / 96
    }

    type Clicks = tokio::sync::mpsc::UnboundedSender<String>;

    /// Ask for the browser part; it arrives in the message loop.
    fn start_browser(
        hwnd: HWND,
        folder: &Path,
        clouds: PathBuf,
        click: Clicks,
    ) -> windows_com::core::Result<()> {
        let options = CoreWebView2EnvironmentOptions::default();
        // SAFETY: called on the thread that runs the message loop, as WebView2 asks.
        unsafe {
            options.set_additional_browser_arguments(BROWSER_ARGUMENTS.to_owned());
            options.set_language("tr".to_owned());
            // Reports of a crash stay on this computer.
            options.set_is_custom_crash_reporting_enabled(true);
            let options: ICoreWebView2EnvironmentOptions = options.into();
            CreateCoreWebView2EnvironmentWithOptions(
                None,
                &HSTRING::from(folder.as_os_str()),
                &options,
                &CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
                    move |error, environment| {
                        let started = error
                            .and_then(|()| environment.ok_or_else(|| E_POINTER.into()))
                            .and_then(|environment| {
                                create_controller(hwnd, environment, clouds, click)
                            });
                        or_give_up(started)
                    },
                )),
            )
        }
    }

    /// Without the browser part there is no screen: end, so that the plain window opens.
    fn or_give_up(started: windows_com::core::Result<()>) -> windows_com::core::Result<()> {
        if started.is_err() {
            // SAFETY: no pointers.
            unsafe { PostQuitMessage(NO_WEBVIEW) };
        }
        started
    }

    unsafe fn create_controller(
        hwnd: HWND,
        environment: ICoreWebView2Environment,
        clouds: PathBuf,
        click: Clicks,
    ) -> windows_com::core::Result<()> {
        let inner = environment.clone();
        // SAFETY: see start_browser.
        unsafe {
            environment.CreateCoreWebView2Controller(
                ComHwnd(hwnd.cast()),
                &CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                    move |error, controller| {
                        let started = error
                            .and_then(|()| controller.ok_or_else(|| E_POINTER.into()))
                            .and_then(|controller| set_up(hwnd, &inner, controller, clouds, click));
                        or_give_up(started)
                    },
                )),
            )
        }
    }

    unsafe fn set_up(
        hwnd: HWND,
        environment: &ICoreWebView2Environment,
        controller: ICoreWebView2Controller,
        clouds: PathBuf,
        click: Clicks,
    ) -> windows_com::core::Result<()> {
        // SAFETY: see start_browser.
        unsafe {
            if let Ok(controller) = controller.cast::<ICoreWebView2Controller2>() {
                controller.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
                    A: 255,
                    R: 8,
                    G: 13,
                    B: 20,
                })?;
            }
            let page = controller.CoreWebView2()?;
            lock_down(&page)?;
            serve(environment, &page, clouds.clone())?;
            listen(&page, clouds, click)?;
            VIEW.set(Some(View {
                controller,
                page: page.clone(),
            }));
            fit(hwnd);
            // The window got the focus before there was a page to pass it on to.
            if GetForegroundWindow() == hwnd {
                focus_page();
            }
            page.Navigate(&HSTRING::from(ORIGIN))
        }
    }

    /// This process has the rights of an ordinary program, and so gets the browser.
    fn open_credit() {
        let (verb, address) = (wide("open"), wide(CREDIT));
        // SAFETY: both texts end with a zero and live until the call is over.
        unsafe {
            ShellExecuteW(
                null_mut(),
                verb.as_ptr(),
                address.as_ptr(),
                null(),
                null(),
                SW_SHOW,
            );
        }
    }

    /// Everything of a browser that this page does not need is off.
    unsafe fn lock_down(page: &ICoreWebView2) -> windows_com::core::Result<()> {
        // SAFETY: see start_browser.
        unsafe {
            let settings = page.Settings()?;
            settings.SetAreDevToolsEnabled(false)?;
            settings.SetAreDefaultContextMenusEnabled(false)?;
            settings.SetAreDefaultScriptDialogsEnabled(false)?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetIsStatusBarEnabled(false)?;
            settings.SetIsZoomControlEnabled(false)?;
            settings.SetIsBuiltInErrorPageEnabled(false)?;
            if let Ok(settings) = settings.cast::<ICoreWebView2Settings3>() {
                settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
            }
            if let Ok(settings) = settings.cast::<ICoreWebView2Settings4>() {
                settings.SetIsGeneralAutofillEnabled(false)?;
                settings.SetIsPasswordAutosaveEnabled(false)?;
            }
            if let Ok(settings) = settings.cast::<ICoreWebView2Settings5>() {
                settings.SetIsPinchZoomEnabled(false)?;
            }
            if let Ok(settings) = settings.cast::<ICoreWebView2Settings6>() {
                settings.SetIsSwipeNavigationEnabled(false)?;
            }
            if let Ok(settings) = settings.cast::<ICoreWebView2Settings8>() {
                settings.SetIsReputationCheckingRequired(false)?;
            }
            let mut token = 0;
            page.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(|_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut url = PWSTR::null();
                    args.Uri(&raw mut url)?;
                    args.SetCancel(page_path(&take_pwstr(url)) != Some(""))
                })),
                &raw mut token,
            )?;
            page.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(|_, args| {
                    let Some(args) = args else { return Ok(()) };
                    args.SetHandled(true)?;
                    let mut url = PWSTR::null();
                    args.Uri(&raw mut url)?;
                    if take_pwstr(url) == CREDIT {
                        open_credit();
                    }
                    Ok(())
                })),
                &raw mut token,
            )?;
            page.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(|_, args| {
                    args.map_or(Ok(()), |args| {
                        args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)
                    })
                })),
                &raw mut token,
            )?;
            page.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(|page, args| {
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    if let Some(args) = args {
                        args.ProcessFailedKind(&raw mut kind)?;
                    }
                    match kind {
                        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => {
                            PostQuitMessage(BROWSER_GONE);
                            Ok(())
                        }
                        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                        | COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => {
                            page.map_or(Ok(()), |page| page.Reload())
                        }
                        // The browser part starts its other helpers again itself.
                        _ => Ok(()),
                    }
                })),
                &raw mut token,
            )
        }
    }

    /// Answer every request of the page from this program.
    unsafe fn serve(
        environment: &ICoreWebView2Environment,
        page: &ICoreWebView2,
        clouds: PathBuf,
    ) -> windows_com::core::Result<()> {
        let environment = environment.clone();
        let mut token = 0;
        // SAFETY: see start_browser.
        unsafe {
            page.AddWebResourceRequestedFilter(
                &HSTRING::from("*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            )?;
            page.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut url = PWSTR::null();
                    args.Request()?.Uri(&raw mut url)?;
                    let url = take_pwstr(url);
                    let path = page_path(&url);
                    let file = (path == Some("clouds.jpg"))
                        .then(|| std::fs::read(&clouds).ok())
                        .flatten();
                    let found = match &file {
                        Some(bytes) => Some((bytes.as_slice(), "image/jpeg")),
                        None => path.and_then(asset),
                    };
                    let (bytes, kind) = found.unwrap_or((b"", "text/plain"));
                    let (code, reason) = if found.is_some() {
                        (200, "OK")
                    } else {
                        (404, "Not Found")
                    };
                    let response = environment.CreateWebResourceResponse(
                        SHCreateMemStream(Some(bytes)).as_ref(),
                        code,
                        &HSTRING::from(reason),
                        &HSTRING::from(headers(kind)),
                    )?;
                    args.SetResponse(&response)
                })),
                &raw mut token,
            )
        }
    }

    /// Pass on what the user clicked.
    unsafe fn listen(
        page: &ICoreWebView2,
        clouds: PathBuf,
        click: Clicks,
    ) -> windows_com::core::Result<()> {
        let mut token = 0;
        // SAFETY: see start_browser.
        unsafe {
            page.add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(move |page, args| {
                    let (Some(page), Some(args)) = (page, args) else {
                        return Ok(());
                    };
                    let mut source = PWSTR::null();
                    args.Source(&raw mut source)?;
                    if page_path(&take_pwstr(source)).is_none() {
                        return Ok(());
                    }
                    let mut text = PWSTR::null();
                    args.TryGetWebMessageAsString(&raw mut text)?;
                    let text = take_pwstr(text);
                    if crate::panel::parse(&text) == Some(crate::panel::Command::Hello)
                        && let Some(message) = clouds_message(&clouds)
                    {
                        page.PostWebMessageAsJson(&HSTRING::from(message))?;
                    }
                    let _ = click.send(text.replace(['\r', '\n'], " "));
                    Ok(())
                })),
                &raw mut token,
            )
        }
    }

    /// Let the page fill the window; hidden while the window is minimised, so that it
    /// draws nothing.
    unsafe fn fit(hwnd: HWND) {
        let Some(view) = view() else { return };
        // SAFETY: the window belongs to this thread.
        unsafe {
            let hidden = IsIconic(hwnd) != 0;
            let _ = view.controller.SetIsVisible(!hidden);
            if !hidden {
                let mut rect: RECT = zeroed();
                GetClientRect(hwnd, &raw mut rect);
                let _ = view.controller.SetBounds(ComRect {
                    left: 0,
                    top: 0,
                    right: rect.right,
                    bottom: rect.bottom,
                });
            }
        }
    }

    /// Keys go to the page, and the page knows that it is in front.
    fn focus_page() {
        if let Some(view) = view() {
            // SAFETY: called on the thread of the window.
            let _ = unsafe {
                view.controller
                    .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)
            };
        }
    }

    unsafe extern "system" fn wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: the pointers in the parameters are those Windows or `Window` put there.
        unsafe {
            match msg {
                FOR_PAGE => {
                    let text = Box::from_raw(lparam as *mut String);
                    if let Some(view) = view() {
                        let _ = view.page.PostWebMessageAsJson(&HSTRING::from(*text));
                    }
                }
                COME_FORWARD => {
                    if IsIconic(hwnd) != 0 {
                        ShowWindow(hwnd, SW_RESTORE);
                    }
                    SetForegroundWindow(hwnd);
                }
                WM_SIZE => {
                    fit(hwnd);
                    if wparam != SIZE_MINIMIZED as WPARAM {
                        return DefWindowProcW(hwnd, msg, wparam, lparam);
                    }
                }
                WM_MOVE => {
                    if let Some(view) = view() {
                        let _ = view.controller.NotifyParentWindowPositionChanged();
                    }
                }
                WM_SETFOCUS => focus_page(),
                WM_GETMINMAXINFO => {
                    let dpi = GetDpiForWindow(hwnd).max(96);
                    let info = &mut *(lparam as *mut MINMAXINFO);
                    info.ptMinTrackSize.x = scale(MIN_WIDTH, dpi);
                    info.ptMinTrackSize.y = scale(MIN_HEIGHT, dpi);
                }
                WM_DPICHANGED => {
                    let rect = &*(lparam as *const RECT);
                    SetWindowPos(
                        hwnd,
                        null_mut(),
                        rect.left,
                        rect.top,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                WM_DESTROY => {
                    if let Some(view) = VIEW.take() {
                        let _ = view.controller.Close();
                    }
                    PostQuitMessage(0);
                }
                _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
        0
    }
}

#[cfg(windows)]
pub use platform::run;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_files_of_the_page_have_an_address() {
        assert_eq!(page_path("https://perde.invalid/"), Some(""));
        assert_eq!(
            page_path("https://perde.invalid/day.jpg?1"),
            Some("day.jpg")
        );
        assert_eq!(page_path("https://perde.invalid.example/"), None);
        assert_eq!(page_path("http://perde.invalid/"), None);
        assert_eq!(page_path("https://example.com/"), None);
        for path in ["../Cargo.toml", "config.json", "clouds.jpg", "day.jpg/"] {
            assert!(asset(path).is_none(), "{path}");
        }
    }

    /// A file that the page asks for and the program does not have would be missing
    /// only on the user's computer.
    #[test]
    fn every_file_the_page_names_is_there() {
        let text = |path| std::str::from_utf8(asset(path).expect(path).0).expect("text");
        let all = [
            "",
            "screen.css",
            "screen.js",
            "beat.js",
            "colours.js",
            "earth.js",
            "globe.js",
            "map.js",
            "sides.js",
            "texts.js",
        ]
        .map(text)
        .concat();
        let mut named = 0;
        for quote in ['"', '\'', '('] {
            for part in all.split(quote).skip(1) {
                let name = part.split(['"', '\'', ')', '?']).next().unwrap_or("");
                let name = name.trim_start_matches(['`', '.', '/']);
                let file = [".js", ".css", ".jpg", ".png", ".webp", ".bin", ".woff2"]
                    .iter()
                    .any(|end| name.ends_with(end));
                if file && name != "clouds.jpg" {
                    assert!(asset(name).is_some(), "{name}");
                    named += 1;
                }
            }
        }
        assert!(named >= 10, "{named}");
    }

    #[test]
    fn the_source_of_the_places_is_named_with_its_link() {
        let (page, _) = asset("").expect("page");
        let link = format!(r#"<a href="{CREDIT}""#);
        assert!(std::str::from_utf8(page).expect("text").contains(&link));
    }

    #[test]
    fn half_an_image_is_not_shown() {
        let mut image = vec![0u8; 20_000];
        image[..3].copy_from_slice(&[0xFF, 0xD8, 0xFF]);
        assert!(!is_jpeg(&image), "cut off");
        image.extend([0xFF, 0xD9]);
        assert!(is_jpeg(&image));
        assert!(!is_jpeg(b"<html>not today</html>"));
    }

    #[test]
    fn the_page_may_load_nothing_from_outside() {
        let headers = headers("text/html");
        assert!(headers.contains("default-src 'none'"));
        assert!(!headers.contains("http"));
    }
}
