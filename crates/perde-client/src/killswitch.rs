//! Kill switch: while the tunnel is not connected, outbound traffic is blocked
//! with Windows Firewall rules named `Perde Kill Switch`.
//!
//! Rule command vectors are pure and tested everywhere; the real `netsh` calls
//! run only when execution is enabled by the desktop entry point, so tests and
//! library users never touch the machine's firewall.

use crate::model::ConnectionState;
use std::sync::atomic::{AtomicBool, Ordering};

/// Block rule name, loopback allow rule name and the program allow rule name.
pub const RULE_BLOCK: &str = "Perde Kill Switch";
pub const RULE_LOOPBACK: &str = "Perde Kill Switch Loopback";
pub const RULE_PROGRAM: &str = "Perde Kill Switch Program";

/// Executable used for firewall rule commands.
pub const NETSH: &str = "netsh.exe";

static EXECUTION_ENABLED: AtomicBool = AtomicBool::new(false);

/// Allow real `netsh` calls (called once by the desktop entry point).
pub fn set_execution_enabled(enabled: bool) {
    EXECUTION_ENABLED.store(enabled, Ordering::Relaxed);
}

fn enabled() -> bool {
    EXECUTION_ENABLED.load(Ordering::Relaxed)
}

/// Arguments that add the block-all-outbound rule.
pub fn block_args() -> Vec<String> {
    vec![
        "advfirewall".to_owned(),
        "firewall".to_owned(),
        "add".to_owned(),
        "rule".to_owned(),
        format!("name={RULE_BLOCK}"),
        "dir=out".to_owned(),
        "action=block".to_owned(),
        "profile=any".to_owned(),
        "enable=yes".to_owned(),
    ]
}

/// Arguments that add the loopback allow rule (placed before the block in priority).
pub fn loopback_args() -> Vec<String> {
    vec![
        "advfirewall".to_owned(),
        "firewall".to_owned(),
        "add".to_owned(),
        "rule".to_owned(),
        format!("name={RULE_LOOPBACK}"),
        "dir=out".to_owned(),
        "action=allow".to_owned(),
        "profile=any".to_owned(),
        "enable=yes".to_owned(),
        "remoteip=127.0.0.0/8,::1".to_owned(),
    ]
}

/// Arguments that allow the Perde executable itself outbound, so the tunnel can
/// connect while every other application is blocked.
pub fn program_args(exe: &std::path::Path) -> Vec<String> {
    vec![
        "advfirewall".to_owned(),
        "firewall".to_owned(),
        "add".to_owned(),
        "rule".to_owned(),
        format!("name={RULE_PROGRAM}"),
        "dir=out".to_owned(),
        "action=allow".to_owned(),
        "profile=any".to_owned(),
        "enable=yes".to_owned(),
        format!("program={}", exe.display()),
    ]
}

/// Arguments that delete the block rule.
pub fn delete_block_args() -> Vec<String> {
    vec![
        "advfirewall".to_owned(),
        "firewall".to_owned(),
        "delete".to_owned(),
        "rule".to_owned(),
        format!("name={RULE_BLOCK}"),
    ]
}

/// Arguments that delete the program allow rule.
pub fn delete_program_args() -> Vec<String> {
    vec![
        "advfirewall".to_owned(),
        "firewall".to_owned(),
        "delete".to_owned(),
        "rule".to_owned(),
        format!("name={RULE_PROGRAM}"),
    ]
}

/// Arguments that delete the loopback allow rule.
pub fn delete_loopback_args() -> Vec<String> {
    vec![
        "advfirewall".to_owned(),
        "firewall".to_owned(),
        "delete".to_owned(),
        "rule".to_owned(),
        format!("name={RULE_LOOPBACK}"),
    ]
}

/// Should outbound traffic be blocked for this state?
#[must_use]
pub fn desired_block(enabled: bool, state: ConnectionState) -> bool {
    enabled && !state.is_connected()
}

fn run_hidden(args: &[String]) -> Result<bool, String> {
    if !enabled() {
        return Err("execution disabled".to_owned());
    }
    let mut command = std::process::Command::new(NETSH);
    command.args(args).stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flashes when netsh runs.
        command.creation_flags(0x0800_0000);
    }
    let status = command.status().map_err(|err| err.to_string())?;
    Ok(status.success())
}

fn add_rules() -> Result<(), String> {
    // Allow rules are added first so loopback and Perde itself stay reachable under the block.
    if !run_hidden(&loopback_args())? {
        return Err("loopback rule failed".to_owned());
    }
    let exe = std::env::current_exe().map_err(|err| err.to_string())?;
    if !run_hidden(&program_args(&exe))? {
        let _ = run_hidden(&delete_loopback_args());
        return Err("program rule failed".to_owned());
    }
    if !run_hidden(&block_args())? {
        let _ = run_hidden(&delete_program_args());
        let _ = run_hidden(&delete_loopback_args());
        return Err("block rule failed".to_owned());
    }
    Ok(())
}

fn delete_rules() -> Result<(), String> {
    let first = run_hidden(&delete_block_args())?;
    let second = run_hidden(&delete_loopback_args())?;
    let third = run_hidden(&delete_program_args())?;
    if !first && !second && !third {
        return Err("no rule removed".to_owned());
    }
    Ok(())
}

/// Kill switch state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KillSwitch {
    enabled: bool,
    applied: bool,
}

impl Default for KillSwitch {
    fn default() -> Self {
        Self {
            enabled: true,
            applied: false,
        }
    }
}

impl KillSwitch {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    #[must_use]
    pub fn applied(&self) -> bool {
        self.applied
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Sync the rules with the connection state using `exec`: called with `true`
    /// to block, `false` to lift. Returns true when the applied state changed.
    pub fn sync_with(
        &mut self,
        state: ConnectionState,
        exec: &mut impl FnMut(bool) -> bool,
    ) -> bool {
        let want = desired_block(self.enabled, state);
        if want == self.applied {
            return false;
        }
        if exec(want) {
            self.applied = want;
            true
        } else {
            false
        }
    }

    /// Sync with the real firewall (no-op unless execution is enabled).
    pub fn sync(&mut self, state: ConnectionState) -> bool {
        self.sync_with(state, &mut real_exec)
    }
}

fn real_exec(block: bool) -> bool {
    if !enabled() {
        return false;
    }
    if block {
        add_rules().is_ok()
    } else {
        // Lifting is best-effort: missing rules are already lifted.
        delete_rules().is_ok() || true
    }
}

/// Remove every rule this program created (on exit or uninstall).
pub fn remove_all() {
    if !enabled() {
        return;
    }
    let _ = run_hidden(&delete_block_args());
    let _ = run_hidden(&delete_loopback_args());
    let _ = run_hidden(&delete_program_args());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_rule_blocks_all_outbound_profiles() {
        let args = block_args();
        assert_eq!(
            args,
            [
                "advfirewall",
                "firewall",
                "add",
                "rule",
                "name=Perde Kill Switch",
                "dir=out",
                "action=block",
                "profile=any",
                "enable=yes",
            ]
        );
    }

    #[test]
    fn loopback_rule_allows_loopback_only() {
        let args = loopback_args();
        assert!(args.contains(&format!("name={RULE_LOOPBACK}")));
        assert!(args.contains(&"action=allow".to_owned()));
        assert!(args.contains(&"remoteip=127.0.0.0/8,::1".to_owned()));
        assert!(args.contains(&"dir=out".to_owned()));
    }

    #[test]
    fn delete_commands_name_both_rules() {
        assert_eq!(
            delete_block_args().last().unwrap(),
            "name=Perde Kill Switch"
        );
        assert_eq!(
            delete_program_args().last().unwrap(),
            "name=Perde Kill Switch Program"
        );
        let args = program_args(std::path::Path::new(
            "C:\\Program Files\\Perde\\perde-client.exe",
        ));
        assert!(args.contains(&"action=allow".to_owned()));
        assert!(args.contains(&"dir=out".to_owned()));
        assert!(args.contains(&"program=C:\\Program Files\\Perde\\perde-client.exe".to_owned()));
        assert_eq!(RULE_PROGRAM, "Perde Kill Switch Program");
        assert_eq!(
            delete_loopback_args().last().unwrap(),
            "name=Perde Kill Switch Loopback"
        );
        assert_eq!(NETSH, "netsh.exe");
        assert_eq!(RULE_BLOCK, "Perde Kill Switch");
    }

    #[test]
    fn decisions_follow_connection_state() {
        assert!(desired_block(true, ConnectionState::Disconnected));
        assert!(desired_block(true, ConnectionState::Connecting));
        assert!(desired_block(true, ConnectionState::Error));
        assert!(!desired_block(true, ConnectionState::Connected));
        assert!(!desired_block(false, ConnectionState::Disconnected));
        assert!(!desired_block(false, ConnectionState::Error));
    }

    #[test]
    fn state_machine_blocks_when_not_connected_and_lifts_when_connected() {
        let mut ks = KillSwitch::new();
        assert!(ks.enabled());
        assert!(!ks.applied());
        let calls = std::cell::RefCell::new(Vec::new());
        let mut exec = |v: bool| {
            calls.borrow_mut().push(v);
            true
        };

        assert!(ks.sync_with(ConnectionState::Connecting, &mut exec));
        assert!(ks.applied());
        assert_eq!(calls.borrow().as_slice(), [true]);

        // Already applied: no repeated command.
        assert!(!ks.sync_with(ConnectionState::Disconnected, &mut exec));
        assert_eq!(calls.borrow().len(), 1);

        assert!(ks.sync_with(ConnectionState::Connected, &mut exec));
        assert!(!ks.applied());
        assert_eq!(calls.borrow().as_slice(), [true, false]);

        // Already lifted and connected: nothing to do.
        assert!(!ks.sync_with(ConnectionState::Connected, &mut exec));
        assert_eq!(calls.borrow().len(), 2);

        // Error blocks again.
        assert!(ks.sync_with(ConnectionState::Error, &mut exec));
        assert!(ks.applied());
        assert_eq!(calls.borrow().as_slice(), [true, false, true]);
    }

    #[test]
    fn failed_command_leaves_state_unchanged_and_retries() {
        let mut ks = KillSwitch::new();
        let mut exec = |_v: bool| false;
        assert!(!ks.sync_with(ConnectionState::Connecting, &mut exec));
        assert!(!ks.applied());
        let mut ok = |_v: bool| true;
        assert!(ks.sync_with(ConnectionState::Connecting, &mut ok));
        assert!(ks.applied());
    }

    #[test]
    fn disabled_kill_switch_never_blocks() {
        let mut ks = KillSwitch::new();
        ks.set_enabled(false);
        let mut calls = Vec::new();
        let mut exec = |v: bool| {
            calls.push(v);
            true
        };
        assert!(!ks.sync_with(ConnectionState::Disconnected, &mut exec));
        assert!(!ks.sync_with(ConnectionState::Error, &mut exec));
        assert!(calls.is_empty());
        assert!(!ks.applied());
    }

    #[test]
    fn real_execution_is_disabled_in_tests() {
        let mut ks = KillSwitch::new();
        assert!(!ks.sync(ConnectionState::Disconnected));
        assert!(!ks.applied());
        remove_all();
    }
}
