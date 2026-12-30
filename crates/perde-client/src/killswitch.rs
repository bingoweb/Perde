//! Kill switch: while the tunnel is not connected, outbound traffic is blocked.
//!
//! Windows Firewall lets block rules win over allow rules, so a "block all" rule
//! would also block the tunnel itself. Instead the default outbound policy of
//! every profile is switched to "block", and two allow rules keep Perde itself
//! (so it can reach the relay) and loopback (so the local bridge works) open.
//! Preserve each local profile's original outbound setting across restarts.
//! Inbound policy is never modified.

use crate::model::ConnectionState;
use std::sync::atomic::{AtomicBool, Ordering};

const POLICY: &str = include_str!("policy.ps1");

static EXECUTION_ENABLED: AtomicBool = AtomicBool::new(false);

pub fn set_execution_enabled(enabled: bool) {
    EXECUTION_ENABLED.store(enabled, Ordering::Relaxed);
}

fn enabled() -> bool {
    EXECUTION_ENABLED.load(Ordering::Relaxed)
}

/// Should outbound traffic be blocked for this state?
#[must_use]
pub fn desired_block(enabled: bool, state: ConnectionState) -> bool {
    enabled && !state.is_connected()
}

fn apply_policy(block: bool) -> std::io::Result<bool> {
    let system = std::env::var_os("SystemRoot")
        .ok_or_else(|| std::io::Error::other("missing system root"))?;
    let mut cmd = std::process::Command::new(
        std::path::PathBuf::from(system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
    );
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    Ok(cmd
        .args(["-NoProfile", "-NonInteractive", "-Command", POLICY])
        .env("PERDE_POLICY", if block { "block" } else { "restore" })
        .env("PERDE_BINARY", std::env::current_exe()?)
        .stdin(std::process::Stdio::null())
        .status()?
        .success())
}

/// Kill switch state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KillSwitch {
    enabled: bool,
    applied: bool,
    uncertain: bool,
}

impl Default for KillSwitch {
    fn default() -> Self {
        Self {
            enabled: true,
            applied: false,
            uncertain: false,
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
        if want == self.applied && !self.uncertain {
            return false;
        }
        if exec(want) {
            self.applied = want;
            self.uncertain = false;
            true
        } else {
            self.uncertain = true;
            false
        }
    }

    pub fn restore(&mut self) {
        self.uncertain = !remove_all();
        if !self.uncertain {
            self.applied = false;
        }
    }

    pub fn verified(&self) -> bool {
        !self.uncertain
    }

    /// Sync with the real firewall (no-op unless execution is enabled).
    pub fn sync(&mut self, state: ConnectionState) -> bool {
        enabled() && self.sync_with(state, &mut real_exec)
    }
}

fn real_exec(block: bool) -> bool {
    apply_policy(block).unwrap_or(false)
}

/// Apply the block policy directly (used by the crash watchdog after the client died).
pub fn enforce_block() -> bool {
    apply_policy(true).unwrap_or(false)
}

/// Block or allow UDP 443 (QUIC) so browsers fall back to TCP through the tunnel.
pub fn set_quic_block(block: bool) -> bool {
    if !enabled() {
        return false;
    }
    let Some(system) = std::env::var_os("SystemRoot") else {
        return false;
    };
    let mut cmd = std::process::Command::new(
        std::path::PathBuf::from(system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
    );
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", POLICY])
        .env("PERDE_QUIC", if block { "block" } else { "allow" })
        .env("PERDE_POLICY", "keep")
        .stdin(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

pub fn remove_all() -> bool {
    !enabled() || real_exec(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_policy_blocks_outbound_on_every_profile() {
        assert!(POLICY.contains("DefaultOutboundAction Block"));
        assert!(POLICY.contains("DefaultOutboundAction $entry.Action"));
        assert!(!POLICY.contains("DefaultInboundAction"));
    }

    #[test]
    fn allow_rules_keep_perde_and_loopback_open() {
        assert!(POLICY.contains("-Program $env:PERDE_BINARY"));
        assert!(POLICY.contains("127.0.0.0/8"));
        assert!(POLICY.contains("::1"));
    }

    #[test]
    fn delete_commands_name_both_rules() {
        assert!(POLICY.contains("Perde Kill Switch Program"));
        assert!(POLICY.contains("Perde Kill Switch Loopback"));
        assert!(POLICY.contains("Remove-NetFirewallRule"));
    }

    #[test]
    fn failed_restore_must_be_retried() {
        let mut ks = KillSwitch::new();
        ks.sync_with(ConnectionState::Connecting, &mut |_| true);
        assert!(!ks.sync_with(ConnectionState::Connected, &mut |_| false));
        assert!(!ks.verified() && ks.applied());
        assert!(ks.sync_with(ConnectionState::Connected, &mut |_| true));
        assert!(ks.verified() && !ks.applied());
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
