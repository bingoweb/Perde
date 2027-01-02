// A window program: without this Windows opens a console beside the window, and
// closing that console would end Perde. Commands attach to the caller's console.
#![cfg_attr(windows, windows_subsystem = "windows")]

/// Print to the console the command was typed in; a window program has none itself.
fn attach_console() {
    #[cfg(windows)]
    // SAFETY: no pointers; failure only means that nothing is printed.
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(
            windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
        );
    }
}

const OPTIONS: &str = "--surum --tani --dns-test --hiz --yuk --duman --geri-al --kaldir --gorev";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args
        .iter()
        .position(|arg| arg == perde_client::watchdog::WATCHDOG_FLAG)
    {
        let pid = args.get(pos + 1).and_then(|v| v.parse().ok()).unwrap_or(0);
        std::process::exit(perde_client::watchdog::run(pid));
    }
    #[cfg(windows)]
    if let Some(pos) = args
        .iter()
        .position(|arg| arg == perde_client::panel::SCREEN_FLAG)
    {
        let pipe = args.get(pos + 1).map_or("", String::as_str);
        std::process::exit(perde_client::screen::run(pipe));
    }
    if let Some(pos) = args.iter().position(|arg| arg == "--duman") {
        attach_console();
        let seconds = args.get(pos + 1).and_then(|v| v.parse().ok()).unwrap_or(30);
        let config_override = args.get(pos + 2).map(String::as_str);
        perde_client::smoke(seconds, config_override);
        return;
    }
    if args.iter().any(|arg| arg == "--geri-al") {
        std::process::exit(i32::from(!perde_client::restore_firewall()));
    }
    if args.iter().any(|arg| arg == "--kaldir") {
        perde_client::uninstall_cleanup();
        return;
    }
    if args.iter().any(|arg| arg == "--gorev") {
        std::process::exit(i32::from(!perde_client::renew_startup_task()));
    }
    if args.iter().any(|arg| arg == "--dns-test") {
        attach_console();
        let config_override = args
            .iter()
            .position(|arg| arg == "--dns-test")
            .and_then(|pos| args.get(pos + 1))
            .map(String::as_str);
        perde_client::dns_test(config_override);
        return;
    }
    if args.iter().any(|arg| arg == "--hiz") {
        attach_console();
        perde_client::speed::speed_test();
        return;
    }
    if let Some(pos) = args.iter().position(|arg| arg == "--yuk") {
        attach_console();
        let seconds = args.get(pos + 1).and_then(|v| v.parse().ok()).unwrap_or(20);
        perde_client::load_test(seconds);
        return;
    }
    if args.iter().any(|arg| arg == "--tani" || arg == "--surum") {
        attach_console();
        if std::env::args().any(|arg| arg == "--surum") {
            println!("Perde {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        perde_client::diagnose();
        return;
    }

    // A mistyped option must never open the window or touch the network.
    if let Some(option) = args
        .iter()
        .skip(1)
        .find(|arg| arg.starts_with("--") && !perde_client::is_window_option(arg))
    {
        attach_console();
        eprintln!("perde: unknown option {option} (known: {OPTIONS})");
        std::process::exit(2);
    }

    #[cfg(windows)]
    {
        use perde_client::elevation;
        let elevated_flag = args.iter().any(|arg| arg == elevation::ELEVATED_FLAG);
        if elevation::should_elevate(elevation::is_admin(), elevated_flag) {
            let forwarded: Vec<String> = args.iter().skip(1).cloned().collect();
            if elevation::relaunch_elevated(&forwarded) {
                return;
            }
            // Elevation refused (UAC cancelled or ShellExecute failed): never run
            // unelevated, because capture and the kill switch would silently fail.
            return;
        }
        if !elevation::is_admin() {
            // Started with --elevated but without administrator rights: refuse too.
            return;
        }
        perde_client::run();
    }

    #[cfg(not(windows))]
    eprintln!("Perde is a Windows 11 application.");
}
