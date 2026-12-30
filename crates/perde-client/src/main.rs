#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(windows)]
    {
        if std::env::args().any(|arg| arg == "--tani") {
            perde_client::diagnose();
            return;
        }
        perde_client::run();
    }

    #[cfg(not(windows))]
    eprintln!("Perde is a Windows 11 application.");
}
