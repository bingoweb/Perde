fn main() {
    if std::env::args().any(|arg| arg == "--tani") {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(
                windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
        perde_client::diagnose();
        return;
    }

    #[cfg(windows)]
    perde_client::run();

    #[cfg(not(windows))]
    eprintln!("Perde is a Windows 11 application.");
}
