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

/// Marks a task created by this version. Older tasks were created with Windows'
/// default limit, which ends the program after 72 hours.
const NO_TIME_LIMIT: &str = "<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>";

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Task definition: start at the user's logon with administrator rights, without
/// a time limit and also on battery power.
#[must_use]
pub fn task_xml(exe: &std::path::Path, user: &str) -> String {
    let exe = xml_escape(&exe.display().to_string());
    let user = xml_escape(user);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    {NO_TIME_LIMIT}
    <Priority>4</Priority>
    <Enabled>true</Enabled>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command></Exec></Actions>
</Task>
"#
    )
}

/// True when the registered task (as `schtasks /XML` prints it) needs no update:
/// no time limit, and it starts this very program.
#[must_use]
pub fn is_current(registered: &str, exe: &std::path::Path) -> bool {
    let command = format!(
        "<Command>{}</Command>",
        xml_escape(&exe.display().to_string())
    );
    registered.contains(NO_TIME_LIMIT)
        && registered.to_lowercase().contains(&command.to_lowercase())
}

/// The task starts with administrator rights without asking, so it may only point
/// at a program that nobody without those rights can replace.
#[must_use]
pub fn may_start(exe: &std::path::Path) -> bool {
    crate::paths::program_files().is_some_and(|folder| crate::paths::lies_under(exe, &folder))
}

/// True when the registered task (as `schtasks /XML` prints it) starts a program
/// that only administrators can replace.
#[must_use]
pub fn starts_installed(registered: &str) -> bool {
    let command = registered
        .split_once("<Command>")
        .and_then(|(_, rest)| rest.split_once("</Command>"))
        .map(|(command, _)| {
            command
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&amp;", "&")
        });
    command.is_some_and(|command| may_start(std::path::Path::new(command.trim().trim_matches('"'))))
}

/// Remove a task that starts a program the user's own programs could replace, as
/// versions up to 0.1.12 registered for a copy outside Program Files. True when
/// one was removed.
pub fn drop_unsafe_task() -> bool {
    registered().is_some_and(|task| !starts_installed(&task)) && remove().is_ok()
}

/// Point an existing task at this program, as Setup does after installing;
/// without a task nothing happens.
pub fn renew() -> Result<(), String> {
    if registered().is_none() {
        return Ok(());
    }
    install(&std::env::current_exe().map_err(|e| e.to_string())?)
}

/// Arguments that register the task from a definition file.
pub fn create_args(definition: &std::path::Path) -> Vec<String> {
    vec![
        "/Create".to_owned(),
        "/TN".to_owned(),
        TASK_NAME.to_owned(),
        "/XML".to_owned(),
        definition.display().to_string(),
        "/F".to_owned(),
    ]
}

/// Arguments that print the registered task definition.
pub fn query_args() -> Vec<String> {
    vec![
        "/Query".to_owned(),
        "/TN".to_owned(),
        TASK_NAME.to_owned(),
        "/XML".to_owned(),
    ]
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

/// Run a command without a window; its output when it succeeded.
fn run_hidden(executable: &str, args: &[String]) -> Result<Option<String>, String> {
    if !enabled() {
        return Err("execution disabled".to_owned());
    }
    let mut command = std::process::Command::new(crate::paths::system_dir().join(executable));
    command.args(args).stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flashes when schtasks runs.
        command.creation_flags(0x0800_0000);
    }
    let output = command.output().map_err(|err| err.to_string())?;
    Ok(output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).replace('\0', "")))
}

/// Install or update the logon task for `exe`.
pub fn install(exe: &std::path::Path) -> Result<(), String> {
    if !enabled() {
        return Err("execution disabled".to_owned());
    }
    if !may_start(exe) {
        return Err("the logon task needs the installed program".to_owned());
    }
    let variable = |name| std::env::var(name).map_err(|err| format!("{name}: {err}"));
    let user = format!("{}\\{}", variable("USERDOMAIN")?, variable("USERNAME")?);
    // Written beside the program, where only administrators may write: the task
    // runs elevated, so nobody else may be able to change its definition.
    let definition = exe.with_file_name("perde-task.xml");
    let bytes: Vec<u8> = std::iter::once(0xFEFF)
        .chain(task_xml(exe, &user).encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    std::fs::write(&definition, bytes).map_err(|err| err.to_string())?;
    let created = run_hidden(SCHTASKS, &create_args(&definition));
    let _ = std::fs::remove_file(&definition);
    created?
        .map(|_| ())
        .ok_or_else(|| "schtasks /Create failed".to_owned())
}

/// Bring the logon task in line with the setting; also renews a task that an
/// older version created.
pub fn reconcile(wanted: bool) -> Result<(), String> {
    if !enabled() {
        return Ok(());
    }
    drop_unsafe_task();
    let registered = registered();
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if wanted
        && !registered
            .as_deref()
            .is_some_and(|task| is_current(task, &exe))
    {
        install(&exe)?;
    } else if !wanted && registered.is_some() {
        remove()?;
    }
    if wanted == is_installed() {
        Ok(())
    } else {
        Err("task state mismatch".into())
    }
}

fn registered() -> Option<String> {
    run_hidden(SCHTASKS, &query_args()).ok().flatten()
}

/// True when the task exists.
pub fn is_installed() -> bool {
    registered().is_some()
}

/// Remove the logon task.
pub fn remove() -> Result<(), String> {
    run_hidden(SCHTASKS, &delete_args())?
        .map(|_| ())
        .ok_or_else(|| "schtasks /Delete failed".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn task_runs_elevated_at_logon_without_a_time_limit() {
        let xml = task_xml(
            Path::new("C:\\Program Files\\A & B\\perde-client.exe"),
            "MSI\\tayla",
        );
        for part in [
            "<LogonTrigger>",
            "<UserId>MSI\\tayla</UserId>",
            "<RunLevel>HighestAvailable</RunLevel>",
            "<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>",
            "<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>",
            "<Command>C:\\Program Files\\A &amp; B\\perde-client.exe</Command>",
        ] {
            assert!(xml.contains(part), "{part}");
        }
        let exe = Path::new("C:\\Program Files\\A & B\\perde-client.exe");
        assert!(is_current(&xml, exe));
        assert!(!is_current(
            &xml,
            Path::new("C:\\Downloads\\perde-client.exe")
        ));
    }

    #[test]
    fn a_task_with_the_default_limit_is_renewed() {
        let exe = Path::new("C:\\x\\perde-client.exe");
        let old = "<ExecutionTimeLimit>PT72H</ExecutionTimeLimit><Command>C:\\x\\perde-client.exe</Command>";
        assert!(!is_current(old, exe));
    }

    #[cfg(windows)]
    #[test]
    fn only_an_installed_program_may_start_at_logon() {
        let installed = crate::paths::program_files()
            .unwrap()
            .join("Perde\\perde-client.exe");
        assert!(may_start(&installed));
        assert!(!may_start(&std::env::temp_dir().join("perde-client.exe")));
    }

    #[cfg(windows)]
    #[test]
    fn a_task_that_starts_a_replaceable_program_is_recognised() {
        let installed = crate::paths::program_files()
            .unwrap()
            .join("Perde")
            .join("perde-client.exe");
        assert!(starts_installed(&task_xml(&installed, "pc\\a")));
        // What versions up to 0.1.12 registered for a copy installed elsewhere.
        assert!(!starts_installed(&task_xml(
            Path::new("D:\\R&D\\perde-client.exe"),
            "pc\\a"
        )));
        assert!(!starts_installed("<Task/>"));
    }

    #[test]
    fn query_and_delete_commands_target_the_same_task() {
        assert_eq!(query_args(), ["/Query", "/TN", "Perde", "/XML"]);
        assert_eq!(delete_args(), ["/Delete", "/TN", "Perde", "/F"]);
        assert_eq!(TASK_NAME, "Perde");
        assert_eq!(SCHTASKS, "schtasks.exe");
        for args in [
            create_args(Path::new("C:\\x\\perde-task.xml")),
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
