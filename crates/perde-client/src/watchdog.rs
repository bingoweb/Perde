//! Crash protection watchdog.
//!
//! The kill switch is lifted while the tunnel is connected (other traffic stays
//! direct). If the client process dies while connected — crash, killed task — the
//! lifted policy would leak. A small watchdog process, started with the client,
//! waits for the client to exit. On a clean exit the client writes a marker file
//! first and the watchdog does nothing; on an unexpected exit the watchdog
//! re-applies the kill-switch block policy so traffic is stopped until Perde
//! starts again.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Allow real watchdog processes (called once by the desktop entry point).
pub fn set_execution_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

/// Command-line flag that puts the executable into watchdog mode.
pub const WATCHDOG_FLAG: &str = "--bekci";

/// Folder for the watchdog's state files (clean-exit marker, kill-switch state).
#[must_use]
pub fn state_dir() -> PathBuf {
    match std::env::var_os("ProgramData") {
        Some(base) if !base.is_empty() => PathBuf::from(base).join("Perde"),
        _ => std::env::temp_dir().join("Perde"),
    }
}

/// Marker written by a clean shutdown; the watchdog stays silent when present.
#[must_use]
pub fn clean_marker_path() -> PathBuf {
    state_dir().join("clean-exit.flag")
}

/// File that mirrors whether the user has the kill switch enabled ("on"/"off").
#[must_use]
pub fn killswitch_state_path() -> PathBuf {
    state_dir().join("killswitch.state")
}

/// Prepare state files for a new run and spawn the watchdog process.
/// Returns false when the watchdog could not be started (the client keeps working).
#[must_use]
pub fn spawn(parent_pid: u32, kill_switch_enabled: bool) -> bool {
    if !ENABLED.load(Ordering::Relaxed) {
        return false;
    }
    let dir = state_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return false;
    }
    let _ = std::fs::remove_file(clean_marker_path());
    write_killswitch_state(kill_switch_enabled);
    #[cfg(windows)]
    {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        use std::os::windows::process::CommandExt;
        let mut command = std::process::Command::new(exe);
        command
            .arg(WATCHDOG_FLAG)
            .arg(parent_pid.to_string())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        command.spawn().is_ok()
    }
    #[cfg(not(windows))]
    {
        let _ = parent_pid;
        true
    }
}

/// Record whether the kill switch is on ("on") or off ("off").
pub fn write_killswitch_state(enabled: bool) {
    let _ = std::fs::create_dir_all(state_dir());
    let _ = std::fs::write(killswitch_state_path(), if enabled { "on" } else { "off" });
}

/// Called by the clean shutdown path: the watchdog will not block after this.
pub fn mark_clean_exit() {
    let _ = std::fs::create_dir_all(state_dir());
    let _ = std::fs::write(clean_marker_path(), "clean");
}

/// Decision taken by the watchdog after the parent exited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterExit {
    /// Clean shutdown or kill switch disabled: do nothing.
    Nothing,
    /// The client died while protection was on: apply the block.
    Block,
}

/// Pure decision so the watchdog's rule can be tested.
#[must_use]
pub fn decide(clean_exit: bool, killswitch_state: Option<&str>) -> AfterExit {
    if clean_exit || killswitch_state == Some("off") {
        AfterExit::Nothing
    } else {
        AfterExit::Block
    }
}

fn wait_for_process(pid: u32) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};
        // SYNCHRONIZE = 0x00100000, INFINITE = 0xFFFFFFFF
        let handle = unsafe { OpenProcess(0x0010_0000, 0, pid) };
        if handle.is_null() {
            return false;
        }
        let result = unsafe { WaitForSingleObject(handle, u32::MAX) };
        unsafe {
            CloseHandle(handle);
        }
        result == 0
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        false
    }
}

/// Watchdog entry point: wait for the parent process, then block if it died
/// unexpectedly while the kill switch was on.
pub fn run(parent_pid: u32) -> i32 {
    if parent_pid == 0 {
        return 1;
    }
    let _ = wait_for_process(parent_pid);
    let clean = clean_marker_path().is_file();
    let state = std::fs::read_to_string(killswitch_state_path()).ok();
    if clean {
        let _ = std::fs::remove_file(clean_marker_path());
    }
    match decide(clean, state.as_deref().map(str::trim)) {
        AfterExit::Nothing => 0,
        AfterExit::Block => {
            crate::killswitch::set_execution_enabled(true);
            i32::from(!crate::killswitch::enforce_block())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_exit_or_disabled_switch_means_no_block() {
        assert_eq!(decide(true, Some("on")), AfterExit::Nothing);
        assert_eq!(decide(true, None), AfterExit::Nothing);
        assert_eq!(decide(false, Some("off")), AfterExit::Nothing);
    }

    #[test]
    fn unexpected_exit_with_protection_on_blocks() {
        assert_eq!(decide(false, Some("on")), AfterExit::Block);
        assert_eq!(decide(false, None), AfterExit::Block);
    }

    #[test]
    fn state_files_live_in_program_data_perde() {
        let dir = state_dir();
        assert_eq!(clean_marker_path().parent(), Some(dir.as_path()));
        assert_eq!(killswitch_state_path().parent(), Some(dir.as_path()));
        assert!(clean_marker_path().ends_with("clean-exit.flag"));
        assert!(killswitch_state_path().ends_with("killswitch.state"));
        assert_eq!(WATCHDOG_FLAG, "--bekci");
    }
}
