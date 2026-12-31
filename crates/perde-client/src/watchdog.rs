//! Crash protection watchdog.
//!
//! If the client process dies unexpectedly (crash, killed task) nobody is left to
//! run the kill switch. A small watchdog process, started with the client, waits
//! for the client to exit. After a clean exit it does nothing. After an unexpected
//! one it blocks outbound traffic when a protected connection was wanted, and
//! otherwise removes the rules the client left behind.
//!
//! State files carry the client's process id, so a client that is restarted at
//! once cannot confuse the watchdog of the previous one.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Allow real watchdog processes (called once by the desktop entry point).
pub fn set_execution_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

/// Command-line flag that puts the executable into watchdog mode.
pub const WATCHDOG_FLAG: &str = "--bekci";

/// Folder for the watchdog's state files: beside the program. Any program may
/// create files under %ProgramData%, and one with the right name switched the
/// crash protection off; only administrators write into the installed program.
#[must_use]
pub fn state_dir() -> PathBuf {
    crate::paths::program_dir().join("state")
}

/// Marker written by a clean shutdown of the client `pid`.
#[must_use]
pub fn clean_marker_path(pid: u32) -> PathBuf {
    state_dir().join(format!("clean-exit-{pid}.flag"))
}

/// Whether the client `pid` currently wants protection ("on"/"off").
#[must_use]
pub fn protection_path(pid: u32) -> PathBuf {
    state_dir().join(format!("protection-{pid}.state"))
}

/// Marker the installer writes before it stops Perde on purpose.
#[must_use]
pub fn stop_marker_path() -> PathBuf {
    state_dir().join("stop.flag")
}

/// Prepare the state files for a new run and start the watchdog process.
/// Returns false when it could not be started (the client keeps working).
#[must_use]
pub fn spawn(parent_pid: u32) -> bool {
    #[cfg(test)]
    crate::trace::note("watchdog");
    if !ENABLED.load(Ordering::Relaxed) {
        return false;
    }
    let _ = std::fs::remove_file(stop_marker_path());
    let _ = std::fs::remove_file(clean_marker_path(parent_pid));
    remove_stale(&state_dir(), STALE_AFTER);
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
        true
    }
}

/// A watchdog reads its files seconds after its client ended, so files this old
/// belong to a watchdog that was killed as well.
const STALE_AFTER: std::time::Duration = std::time::Duration::from_hours(24);

fn remove_stale(dir: &Path, age: std::time::Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let ours = name.starts_with("clean-exit-") || name.starts_with("protection-");
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|time| time.elapsed().is_ok_and(|elapsed| elapsed >= age));
        if ours && old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// True when the client or the installer ended the client on purpose.
fn ended_on_purpose(clean_marker: &Path, stop_marker: &Path) -> bool {
    clean_marker.is_file() || stop_marker.is_file()
}

/// Record whether this client wants protection right now.
pub fn write_protection(wanted: bool) {
    #[cfg(test)]
    crate::trace::note(if wanted { "wanted" } else { "unwanted" });
    if ENABLED.load(Ordering::Relaxed) {
        let _ = std::fs::create_dir_all(state_dir());
        let _ = std::fs::write(
            protection_path(std::process::id()),
            if wanted { "on" } else { "off" },
        );
    }
}

/// Called by the clean shutdown path: the watchdog will not act after this.
pub fn mark_clean_exit() {
    #[cfg(test)]
    crate::trace::note("clean");
    if ENABLED.load(Ordering::Relaxed) {
        let _ = std::fs::create_dir_all(state_dir());
        let _ = std::fs::write(clean_marker_path(std::process::id()), "clean");
    }
}

/// Decision taken by the watchdog after the parent exited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterExit {
    /// Clean shutdown: the client already restored everything.
    Nothing,
    /// Unexpected exit without a wanted protection: remove leftover rules.
    Restore,
    /// Unexpected exit while protection was wanted: block outbound traffic.
    Block,
}

/// Pure decision so the watchdog's rule can be tested. A missing state file is
/// treated as "protection wanted", the safe side.
#[must_use]
pub fn decide(clean_exit: bool, protection: Option<&str>) -> AfterExit {
    match (clean_exit, protection) {
        (true, _) => AfterExit::Nothing,
        (false, Some("off")) => AfterExit::Restore,
        (false, _) => AfterExit::Block,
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

/// Watchdog entry point: wait for the parent process, then act on how it ended.
pub fn run(parent_pid: u32) -> i32 {
    if parent_pid == 0 {
        return 1;
    }
    let _ = wait_for_process(parent_pid);
    let clean = ended_on_purpose(&clean_marker_path(parent_pid), &stop_marker_path());
    let state = std::fs::read_to_string(protection_path(parent_pid)).ok();
    let _ = std::fs::remove_file(clean_marker_path(parent_pid));
    let _ = std::fs::remove_file(protection_path(parent_pid));
    crate::killswitch::set_execution_enabled(true);
    let done = match decide(clean, state.as_deref().map(str::trim)) {
        AfterExit::Nothing => true,
        AfterExit::Restore => crate::killswitch::remove_all(),
        AfterExit::Block => crate::killswitch::enforce_block(),
    };
    i32::from(!done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_exit_needs_no_action() {
        assert_eq!(decide(true, Some("on")), AfterExit::Nothing);
        assert_eq!(decide(true, Some("off")), AfterExit::Nothing);
        assert_eq!(decide(true, None), AfterExit::Nothing);
    }

    #[test]
    fn unexpected_exit_blocks_only_when_protection_was_wanted() {
        assert_eq!(decide(false, Some("on")), AfterExit::Block);
        assert_eq!(decide(false, None), AfterExit::Block);
        assert_eq!(decide(false, Some("off")), AfterExit::Restore);
    }

    #[test]
    fn state_files_belong_to_one_process() {
        let dir = state_dir();
        for path in [clean_marker_path(7), protection_path(7), stop_marker_path()] {
            assert_eq!(path.parent(), Some(dir.as_path()));
        }
        assert_ne!(clean_marker_path(7), clean_marker_path(8));
        assert_ne!(protection_path(7), protection_path(8));
        assert_eq!(WATCHDOG_FLAG, "--bekci");
    }

    #[test]
    fn either_marker_means_the_end_was_on_purpose() {
        let dir = std::env::temp_dir().join(format!("perde-markers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (clean, stop) = (dir.join("clean"), dir.join("stop"));
        assert!(!ended_on_purpose(&clean, &stop));
        std::fs::write(&stop, "setup").unwrap();
        assert!(ended_on_purpose(&clean, &stop));
        std::fs::remove_file(&stop).unwrap();
        std::fs::write(&clean, "clean").unwrap();
        assert!(ended_on_purpose(&clean, &stop));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_old_state_files_are_removed() {
        let dir = std::env::temp_dir().join(format!("perde-stale-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in [
            "clean-exit-1.flag",
            "protection-1.state",
            "policy-error.txt",
        ] {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        remove_stale(&dir, STALE_AFTER);
        assert!(dir.join("protection-1.state").is_file());
        remove_stale(&dir, std::time::Duration::ZERO);
        assert!(!dir.join("clean-exit-1.flag").exists());
        assert!(!dir.join("protection-1.state").exists());
        assert!(dir.join("policy-error.txt").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tests_never_start_a_watchdog() {
        assert!(!spawn(std::process::id()));
    }
}
