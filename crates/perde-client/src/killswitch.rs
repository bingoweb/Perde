//! Kill switch: which outbound traffic may pass in each connection state.
//!
//! The rules themselves are in `wfp`. Perde 0.1.9 and earlier changed Windows
//! Firewall instead; what such a version left behind is undone once by a script.

use crate::model::ConnectionState;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const LEGACY_CLEANUP: &str = include_str!("policy.ps1");

static EXECUTION_ENABLED: AtomicBool = AtomicBool::new(false);

/// Allow real changes to the filters. Called only by the desktop entry point.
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
    /// Only Perde itself and what keeps the network connection alive pass.
    Block,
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

/// Set the filters for `policy`. A failure leaves its reason in the state folder:
/// a silent failure here is what kept 0.1.8 from ever connecting.
fn apply_policy(policy: Policy) -> bool {
    report(
        "policy-error.txt",
        &format!("{policy:?}"),
        crate::wfp::apply(policy),
    )
}

fn report(file: &str, step: &str, result: std::io::Result<()>) -> bool {
    let log = crate::watchdog::state_dir().join(file);
    match result {
        Ok(()) => {
            let _ = std::fs::remove_file(log);
            true
        }
        Err(err) => {
            let _ = std::fs::create_dir_all(crate::watchdog::state_dir());
            let _ = std::fs::write(log, format!("{step}: {err}"));
            false
        }
    }
}

/// True when a stored firewall rule was written by Perde 0.1.9 or earlier.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_legacy_rule(rule: &str) -> bool {
    ["|Name=Perde Kill Switch", "|Name=Perde QUIC Engeli|"]
        .iter()
        .any(|name| rule.contains(name))
}

/// True when an older version left a firewall change behind.
#[cfg(windows)]
fn legacy_present() -> bool {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegEnumValueW, RegOpenKeyExW,
    };
    const RULES: &str =
        r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules";
    const ERROR_MORE_DATA: u32 = 234;
    let open = |path: &str| {
        let path: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: path is NUL-terminated; key receives an owned handle.
        let code =
            unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, KEY_READ, &raw mut key) };
        (code == 0).then_some(key)
    };
    if let Some(key) = open(r"SOFTWARE\Perde") {
        // SAFETY: opened above, closed once.
        unsafe { RegCloseKey(key) };
        return true;
    }
    let Some(key) = open(RULES) else {
        return false;
    };
    let (mut name, mut data) = ([0u16; 512], vec![0u16; 8192]);
    let mut found = false;
    for index in 0.. {
        let mut name_len = name.len() as u32;
        let mut bytes = (data.len() * 2) as u32;
        // SAFETY: both buffers are as long as stated.
        let code = unsafe {
            RegEnumValueW(
                key,
                index,
                name.as_mut_ptr(),
                &raw mut name_len,
                std::ptr::null(),
                std::ptr::null_mut(),
                data.as_mut_ptr().cast(),
                &raw mut bytes,
            )
        };
        // A rule too long for the buffer is not one of ours.
        if code == ERROR_MORE_DATA {
            continue;
        }
        if code != 0 {
            break;
        }
        if is_legacy_rule(&String::from_utf16_lossy(&data[..bytes as usize / 2])) {
            found = true;
            break;
        }
    }
    // SAFETY: opened above, closed once.
    unsafe { RegCloseKey(key) };
    found
}

#[cfg(not(windows))]
fn legacy_present() -> bool {
    false
}

fn run_legacy_cleanup() -> std::io::Result<()> {
    // Neither the program nor its modules come from a path a user's variables name.
    let home = crate::paths::system_dir().join(r"WindowsPowerShell\v1.0");
    let mut cmd = std::process::Command::new(home.join("powershell.exe"));
    cmd.env("PSModulePath", home.join("Modules"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let output = cmd
        .args(["-NoProfile", "-NonInteractive", "-Command", LEGACY_CLEANUP])
        .stdin(std::process::Stdio::null())
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(std::io::Error::other(
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

/// Undo the firewall changes of an older version, if there are any. Takes a few
/// seconds when there are, so the window never waits for it.
pub fn clean_legacy() -> bool {
    !enabled()
        || !legacy_present()
        || report("legacy-error.txt", "legacy cleanup", run_legacy_cleanup())
}

/// Set while an older version's firewall change could not be undone.
static LEGACY_LEFT: AtomicBool = AtomicBool::new(false);

/// True while Windows Firewall may still block because of an older version.
pub fn legacy_left() -> bool {
    LEGACY_LEFT.load(Ordering::Relaxed)
}

/// Repeat the cleanup until it succeeds, then look once more: an older version
/// that was just stopped may still have a script of its own running.
pub fn clean_legacy_until_done() {
    clean_until(clean_legacy, std::thread::sleep);
}

fn clean_until(clean: impl Fn() -> bool, wait: impl Fn(Duration)) {
    for pause in [40, 0] {
        while !clean() {
            LEGACY_LEFT.store(true, Ordering::Relaxed);
            wait(Duration::from_secs(5));
        }
        LEGACY_LEFT.store(false, Ordering::Relaxed);
        wait(Duration::from_secs(pause));
    }
}

/// Kill switch state holder; idempotent so repeated state changes do not
/// repeat the work.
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

    /// Another process may have changed the filters: set them again at the next
    /// sync instead of trusting what this one set last.
    pub fn forget(&mut self) {
        self.applied = None;
    }

    /// Apply the policy for `state` with the real filters.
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

/// Remove every filter of Perde.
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
    fn only_rules_of_older_versions_count_as_legacy() {
        for name in [
            "Perde Kill Switch",
            "Perde Kill Switch Program",
            "Perde Kill Switch Loopback",
            "Perde QUIC Engeli",
        ] {
            assert!(is_legacy_rule(&format!(
                "v2.33|Action=Allow|Active=TRUE|Dir=Out|Name={name}|"
            )));
            assert!(LEGACY_CLEANUP.contains(&format!("'{name}'")));
        }
        assert!(!is_legacy_rule(
            r"v2.33|Action=Allow|App=C:\Perde\x.exe|Name=Perdeci|"
        ));
    }

    #[test]
    fn a_failed_cleanup_is_shown_and_repeated() {
        let left = std::cell::Cell::new(2);
        let seen = std::cell::RefCell::new(Vec::new());
        clean_until(
            || left.replace(left.get().max(1) - 1) == 0,
            |pause| seen.borrow_mut().push((pause.as_secs(), legacy_left())),
        );
        assert_eq!(
            seen.into_inner(),
            [(5, true), (5, true), (40, false), (0, false)]
        );
    }

    /// The real script against a pretend firewall: files instead of profiles, a
    /// throwaway registry key, and other command names, so nothing real can run.
    #[cfg(windows)]
    #[test]
    fn legacy_cleanup_restores_the_original_setting() {
        const FAKE: &str = r#"
$fw = $env:PERDE_FAKE
function Get-FakeProfile { param($Profile, $PolicyStore)
    [pscustomobject]@{ Name = $Profile; DefaultOutboundAction = [IO.File]::ReadAllText("$fw\$Profile") } }
function Set-FakeProfile { param($Profile, $DefaultOutboundAction)
    [IO.File]::WriteAllText("$fw\$Profile", $DefaultOutboundAction) }
function Get-FakeRule { 'Perde QUIC Engeli', 'Baska' | % { [pscustomobject]@{ DisplayName = $_ } } }
function Remove-FakeRule { param([Parameter(ValueFromPipeline)]$Rule)
    process { [IO.File]::AppendAllText("$fw\removed", $Rule.DisplayName) } }
New-Item $key | Out-Null
New-ItemProperty $key -Name OutboundBackup -Value '[{"Name":"Domain","Action":"Allow"},{"Name":"Public","Action":"NotConfigured"}]' | Out-Null
"#;
        let id = std::process::id();
        let dir = std::env::temp_dir().join(format!("perde-legacy-{id}"));
        std::fs::create_dir_all(&dir).unwrap();
        for profile in ["Domain", "Public"] {
            std::fs::write(dir.join(profile), "Block").unwrap();
        }
        let key = format!(r"HKCU:\Software\PerdeTest-{id}");
        let script = format!("$key = '{key}'\n{FAKE}{LEGACY_CLEANUP}\nTest-Path $key")
            .replace(r"HKLM:\SOFTWARE\Perde", &key)
            .replace(r"Global\PerdePolicy", &format!(r"Local\PerdePolicy-{id}"))
            .replace("-NetFirewall", "-Fake");
        assert!(!script.contains("HKLM:"));
        let output = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .env("PERDE_FAKE", &dir)
            .output()
            .unwrap();
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
        let result = (read("Domain"), read("Public"), read("removed"));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            result,
            (
                "Allow".into(),
                "NotConfigured".into(),
                "Perde QUIC Engeli".into()
            )
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "False");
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
