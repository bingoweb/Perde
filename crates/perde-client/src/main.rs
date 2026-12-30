fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|arg| arg == "--duman") {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(
                windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
        let seconds = args.get(pos + 1).and_then(|v| v.parse().ok()).unwrap_or(30);
        let config_override = args.get(pos + 2).map(String::as_str);
        perde_client::smoke(seconds, config_override);
        return;
    }
    if args.iter().any(|arg| arg == "--tani" || arg == "--surum") {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(
                windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
        if std::env::args().any(|arg| arg == "--surum") {
            println!("Perde {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        perde_client::diagnose();
        return;
    }

    #[cfg(windows)]
    perde_client::run();

    #[cfg(not(windows))]
    eprintln!("Perde is a Windows 11 application.");
}
