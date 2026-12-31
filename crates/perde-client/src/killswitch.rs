//! Firewall policy that follows the connection.
//!
//! Windows Firewall lets block rules win over allow rules, so a "block all" rule
//! would also block the tunnel itself. Instead the default outbound policy of
//! every profile is switched to "block", and two allow rules keep Perde itself
//! (so it can reach the relay) and IPv4 loopback open. Windows Firewall refuses
//! `::1` as a rule address; loopback traffic is exempt from filtering anyway.
//! Preserve each local profile's original outbound setting across restarts.
//! Inbound policy is never modified.

use crate::model::ConnectionState;
use std::sync::atomic::{AtomicBool, Ordering};

const POLICY: &str = include_str!("policy.ps1");

static EXECUTION_ENABLED: AtomicBool = AtomicBool::new(false);

/// Allow running real firewall commands. Called only by the desktop entry point.
pub fn set_execution_enabled(enabled: bool) {
    EXECUTION_ENABLED.store(enabled, Ordering::Relaxed);
}

fn enabled() -> bool {
    EXECUTION_ENABLED.load(Ordering::Relaxed)
}

/// What the firewall should do for the current connection state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// Perde is not in use: the machine's own settings, nothing blocked.
    Open,
    /// The tunnel carries web and DNS; only QUIC, which it cannot carry, is blocked.
    Tunnel,
    /// The tunnel is wanted but down: outbound traffic is blocked by default.
    /// Perde is let through, and so is every allow rule already on the machine.
    Block,
}

impl Policy {
    /// Values of `PERDE_POLICY` and `PERDE_QUIC` for policy.ps1.
    fn script_values(self) -> (&'static str, &'static str) {
        match self {
            Self::Open => ("restore", "allow"),
            Self::Tunnel => ("restore", "block"),
            Self::Block => ("block", "block"),
        }
    }
}

/// The kill switch cuts traffic only while a wanted connection is missing. A
/// disconnected client (never started, or closed by the user) blocks nothing.
#[must_use]
pub fn desired_policy(enabled: bool, state: ConnectionState) -> Policy {
    match state {
        ConnectionState::Connected => Policy::Tunnel,
        ConnectionState::Connecting | ConnectionState::Error if enabled => Policy::Block,
        _ => Policy::Open,
    }
}

fn run_policy(policy: Policy) -> std::io::Result<()> {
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
    let (outbound, quic) = policy.script_values();
    let output = cmd
        .args(["-NoProfile", "-NonInteractive", "-Command", POLICY])
        .env("PERDE_POLICY", outbound)
        .env("PERDE_QUIC", quic)
        .env("PERDE_BINARY", std::env::current_exe()?)
        .stdin(std::process::Stdio::null())
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(std::io::Error::other(
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

/// Run the policy script. A failure leaves its reason in the state folder:
/// a silent failure here is what kept 0.1.8 from ever connecting.
fn apply_policy(policy: Policy) -> bool {
    let log = crate::watchdog::state_dir().join("policy-error.txt");
    match run_policy(policy) {
        Ok(()) => {
            let _ = std::fs::remove_file(log);
            true
        }
        Err(err) => {
            let _ = std::fs::create_dir_all(crate::watchdog::state_dir());
            let _ = std::fs::write(log, format!("{policy:?}: {err}"));
            false
        }
    }
}

/// Kill switch state holder; idempotent so repeated state changes do not spawn
/// repeated firewall commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KillSwitch {
    enabled: bool,
    /// Last policy known to be active; `None` until the first success, because
    /// an earlier run may have left anything behind.
    applied: Option<Policy>,
    uncertain: bool,
}

impl Default for KillSwitch {
    fn default() -> Self {
        Self {
            enabled: true,
            applied: None,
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

    /// True while outbound traffic is known to be blocked.
    #[must_use]
    pub fn applied(&self) -> bool {
        self.applied == Some(Policy::Block)
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Apply the policy for `state` with `exec`. Returns true when it changed.
    pub fn sync_with(
        &mut self,
        state: ConnectionState,
        exec: &mut impl FnMut(Policy) -> bool,
    ) -> bool {
        let want = desired_policy(self.enabled, state);
        if self.applied == Some(want) && !self.uncertain {
            return false;
        }
        self.uncertain = !exec(want);
        if !self.uncertain {
            self.applied = Some(want);
        }
        !self.uncertain
    }

    pub fn verified(&self) -> bool {
        !self.uncertain
    }

    /// Apply the policy for `state` with real firewall commands.
    pub fn sync(&mut self, state: ConnectionState) -> bool {
        #[cfg(test)]
        if crate::trace::active() {
            return self.sync_with(state, &mut crate::trace::policy);
        }
        enabled() && self.sync_with(state, &mut apply_policy)
    }
}

/// Block outbound traffic after a crash (used by the watchdog process).
pub fn enforce_block() -> bool {
    apply_policy(Policy::Block)
}

/// Remove everything Perde added to the firewall and restore the original policy.
pub fn remove_all() -> bool {
    #[cfg(test)]
    if crate::trace::active() {
        return crate::trace::policy(Policy::Open);
    }
    !enabled() || apply_policy(Policy::Open)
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
    }

    /// Windows Firewall itself judges every address the policy uses. The rule
    /// object lives in memory only, so no administrator rights are needed and
    /// nothing is changed on the machine.
    #[cfg(windows)]
    #[test]
    fn windows_firewall_accepts_every_policy_address() {
        let addresses: Vec<&str> = POLICY
            .lines()
            .filter_map(|line| line.split_once("-RemoteAddress "))
            .flat_map(|(_, tail)| tail.split('|').next().unwrap_or(tail).split(','))
            .map(|address| address.trim().trim_matches('\''))
            .collect();
        assert!(!addresses.is_empty());
        for address in addresses {
            let script = format!(
                "$ErrorActionPreference='Stop'; (New-Object -ComObject HNetCfg.FWRule).RemoteAddresses = '{address}'"
            );
            let accepted = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", &script])
                .output()
                .expect("powershell")
                .status
                .success();
            assert!(accepted, "Windows Firewall rejects {address}");
        }
    }

    /// Two real runs of the script against a pretend firewall (files instead of
    /// profiles, a throwaway registry key): the restore of a killed client is still
    /// running when the watchdog blocks. The original setting must survive.
    #[cfg(windows)]
    #[test]
    fn overlapping_runs_keep_the_original_setting() {
        const FAKE: &str = r#"
$fw = $env:PERDE_FAKE
function Get-FakeProfile { param($Name, $Profile, $PolicyStore)
    foreach ($p in 'Domain','Private','Public') { if (!$Profile -or $Profile -eq $p) {
        [pscustomobject]@{ Name = $p; Enabled = 'True'; DefaultOutboundAction = [IO.File]::ReadAllText("$fw\$p") } } } }
function Set-FakeProfile { param($Profile, $DefaultOutboundAction)
    foreach ($p in $Profile) { [IO.File]::WriteAllText("$fw\$p", $DefaultOutboundAction) } }
function New-FakeRule { }
function Remove-FakeRule { }
function Get-FakeRule { if ($env:PERDE_SLOW) { [IO.File]::WriteAllText("$fw\slow", ''); Start-Sleep -Seconds 4 } }
"#;
        let id = std::process::id();
        let dir = std::env::temp_dir().join(format!("perde-policy-{id}"));
        std::fs::create_dir_all(&dir).unwrap();
        let profiles = ["Domain", "Private", "Public"];
        for profile in profiles {
            std::fs::write(dir.join(profile), "Allow").unwrap();
        }
        let key = format!(r"HKCU:\Software\PerdeTest-{id}");
        let script = format!("{FAKE}{POLICY}")
            .replace(r"HKLM:\SOFTWARE\Perde", &key)
            .replace(r"Global\PerdePolicy", &format!(r"Local\PerdePolicy-{id}"))
            // Other names, so no real firewall command can ever run from here.
            .replace("-NetFirewall", "-Fake");
        assert!(script.contains(&key) && !script.contains("HKLM:"));
        let start = |policy: &str, slow: &str| {
            std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", &script])
                .env("PERDE_POLICY", policy)
                .env("PERDE_QUIC", "")
                .env("PERDE_SLOW", slow)
                .env("PERDE_FAKE", &dir)
                .env("PERDE_BINARY", "perde-client.exe")
                .spawn()
                .unwrap()
        };
        let actions = || profiles.map(|p| std::fs::read_to_string(dir.join(p)).unwrap());
        assert!(start("block", "").wait().unwrap().success());
        assert_eq!(actions(), ["Block"; 3]);

        let mut restore = start("restore", "1");
        for _ in 0..300 {
            if dir.join("slow").is_file() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let mut block = start("block", "");
        assert!(restore.wait().unwrap().success());
        assert!(block.wait().unwrap().success());
        let after_crash = actions();
        assert!(start("restore", "").wait().unwrap().success());
        let restored = actions();
        let key_left = std::process::Command::new("reg.exe")
            .args(["delete", &key.replace("HKCU:", "HKCU"), "/f"])
            .output()
            .unwrap()
            .status
            .success();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(after_crash, ["Block"; 3]);
        assert_eq!(restored, ["Allow"; 3]);
        assert!(!key_left, "restore must remove its registry key");
    }

    #[test]
    fn delete_commands_name_both_rules() {
        assert!(POLICY.contains("Perde Kill Switch Program"));
        assert!(POLICY.contains("Perde Kill Switch Loopback"));
        assert!(POLICY.contains("Remove-NetFirewallRule"));
    }

    #[test]
    fn every_policy_sets_both_script_values() {
        assert_eq!(Policy::Open.script_values(), ("restore", "allow"));
        assert_eq!(Policy::Tunnel.script_values(), ("restore", "block"));
        assert_eq!(Policy::Block.script_values(), ("block", "block"));
        for value in ["block", "restore", "allow"] {
            assert!(POLICY.contains(&format!("'{value}'")));
        }
        assert!(POLICY.contains("Perde QUIC Engeli"));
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
        use ConnectionState::{Connected, Connecting, Disconnected, Error};
        assert_eq!(desired_policy(true, Disconnected), Policy::Open);
        assert_eq!(desired_policy(true, Connecting), Policy::Block);
        assert_eq!(desired_policy(true, Error), Policy::Block);
        assert_eq!(desired_policy(true, Connected), Policy::Tunnel);
        assert_eq!(desired_policy(false, Disconnected), Policy::Open);
        assert_eq!(desired_policy(false, Error), Policy::Open);
        assert_eq!(desired_policy(false, Connected), Policy::Tunnel);
    }

    #[test]
    fn traffic_is_blocked_only_while_a_wanted_connection_is_missing() {
        let mut ks = KillSwitch::new();
        assert!(ks.enabled() && !ks.applied());
        let mut calls = Vec::new();
        for state in [
            ConnectionState::Connecting,
            ConnectionState::Error,
            ConnectionState::Connected,
            ConnectionState::Connected,
            ConnectionState::Error,
            ConnectionState::Disconnected,
        ] {
            ks.sync_with(state, &mut |policy| {
                calls.push(policy);
                true
            });
        }
        // Repeated states run no repeated command.
        assert_eq!(
            calls,
            [Policy::Block, Policy::Tunnel, Policy::Block, Policy::Open]
        );
        assert!(!ks.applied());
    }

    #[test]
    fn first_sync_clears_what_an_earlier_run_left_behind() {
        let mut ks = KillSwitch::new();
        ks.set_enabled(false);
        let mut calls = Vec::new();
        assert!(ks.sync_with(ConnectionState::Disconnected, &mut |policy| {
            calls.push(policy);
            true
        }));
        assert_eq!(calls, [Policy::Open]);
    }

    #[test]
    fn failed_command_leaves_state_unchanged_and_retries() {
        let mut ks = KillSwitch::new();
        assert!(!ks.sync_with(ConnectionState::Connecting, &mut |_| false));
        assert!(!ks.applied() && !ks.verified());
        assert!(ks.sync_with(ConnectionState::Connecting, &mut |_| true));
        assert!(ks.applied());
    }

    #[test]
    fn real_execution_is_disabled_in_tests() {
        let mut ks = KillSwitch::new();
        assert!(!ks.sync(ConnectionState::Connecting));
        assert!(!ks.applied());
        assert!(remove_all());
    }
}
