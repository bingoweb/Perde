//! Logon auto-start through a Windows Task Scheduler task named `Perde`.
//!
//! Command vectors are built by pure functions so they can be tested on every
//! platform; the actual `schtasks` call only runs when execution is enabled by
//! the desktop entry point and stays a no-op in tests.

use std::sync::atomic::{AtomicBool, Ordering};

/// Name of the scheduled task.
pub const TASK_NAME: &str = "Perde";

/// Executable used for the task commands.
pub const SCHTASKS: &str = "schtasks.exe";

static EXECUTION_ENABLED: AtomicBool = AtomicBool::new(false);

/// Allow real `schtasks` calls (called once by the desktop entry point).
pub fn set_execution_enabled(enabled: bool) {
    EXECUTION_ENABLED.store(enabled, Ordering::Relaxed);
}

fn enabled() -> bool {
    EXECUTION_ENABLED.load(Ordering::Relaxed)
}

/// Arguments that create or update the logon task with highest privileges.
pub fn create_args(exe: &std::path::Path) -> Vec<String> {
    vec![
        "/Create".to_owned(),
        "/TN".to_owned(),
        TASK_NAME.to_owned(),
        "/TR".to_owned(),
        format!("\"{}\"", exe.display()),
        "/SC".to_owned(),
        "ONLOGON".to_owned(),
        "/RL".to_owned(),
        "HIGHEST".to_owned(),
        "/F".to_owned(),
    ]
}

/// Arguments that query the task.
pub fn query_args() -> Vec<String> {
    vec!["/Query".to_owned(), "/TN".to_owned(), TASK_NAME.to_owned()]
}

/// Arguments that remove the task.
pub fn delete_args() -> Vec<String> {
    vec![
        "/Delete".to_owned(),
        "/TN".to_owned(),
        TASK_NAME.to_owned(),
        "/F".to_owned(),
    ]
}

fn run_hidden(executable: &str, args: &[String]) -> Result<bool, String> {
    if !enabled() {
        return Err("execution disabled".to_owned());
    }
    let mut command = std::process::Command::new(executable);
    command.args(args).stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flashes when schtasks runs.
        command.creation_flags(0x0800_0000);
    }
    let status = command.status().map_err(|err| err.to_string())?;
    Ok(status.success())
}

/// Install or update the logon task for `exe`.
pub fn install(exe: &std::path::Path) -> Result<(), String> {
    let args = create_args(exe);
    match run_hidden(SCHTASKS, &args)? {
        true => Ok(()),
        false => Err("schtasks /Create failed".to_owned()),
    }
}

pub fn reconcile(wanted: bool) -> Result<(), String> {
    if !enabled() {
        return Ok(());
    }
    if wanted != is_installed() {
        if wanted {
            install(&std::env::current_exe().map_err(|e| e.to_string())?)?;
        } else {
            remove()?;
        }
    }
    if wanted == is_installed() {
        Ok(())
    } else {
        Err("task state mismatch".into())
    }
}

/// True when the task exists.
pub fn is_installed() -> bool {
    let args = query_args();
    matches!(run_hidden(SCHTASKS, &args), Ok(true))
}

/// Remove the logon task.
pub fn remove() -> Result<(), String> {
    let args = delete_args();
    match run_hidden(SCHTASKS, &args)? {
        true => Ok(()),
        false => Err("schtasks /Delete failed".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn create_command_runs_at_logon_with_highest_privileges() {
        let args = create_args(Path::new("C:\\Program Files\\Perde\\perde-client.exe"));
        assert_eq!(
            args,
            [
                "/Create",
                "/TN",
                "Perde",
                "/TR",
                "\"C:\\Program Files\\Perde\\perde-client.exe\"",
                "/SC",
                "ONLOGON",
                "/RL",
                "HIGHEST",
                "/F",
            ]
        );
    }

    #[test]
    fn query_and_delete_commands_target_the_same_task() {
        assert_eq!(query_args(), ["/Query", "/TN", "Perde"]);
        assert_eq!(delete_args(), ["/Delete", "/TN", "Perde", "/F"]);
        assert_eq!(TASK_NAME, "Perde");
        assert_eq!(SCHTASKS, "schtasks.exe");
        for args in [
            create_args(Path::new("C:\\x\\perde-client.exe")),
            query_args(),
            delete_args(),
        ] {
            assert!(args.iter().any(|a| a == TASK_NAME));
        }
    }

    #[test]
    fn execution_is_disabled_until_the_entry_point_enables_it() {
        // The test process never enables execution, so no real task is touched.
        assert!(!enabled());
        assert!(install(Path::new("C:\\x\\perde-client.exe")).is_err());
        assert!(!is_installed());
        assert!(remove().is_err());
    }
}
