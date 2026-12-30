//! Signed automatic update: checks the latest GitHub Release manifest, verifies the
//! Ed25519 signature with the embedded public key, downloads each file to
//! %LOCALAPPDATA%\\Perde\\update with a SHA-256 check, and applies it on the next start.

use base64::Engine;
use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Public key (base64, raw 32 bytes) that signs every update manifest.
pub const UPDATE_PUBLIC_KEY: &str = "igG+sOUC7evbIoPcuAkkD4Ca+H0jT600Bxad/Z35HFw=";

/// URL of the latest release manifest on GitHub.
pub const MANIFEST_URL: &str =
    "https://github.com/bingoweb/Perde/releases/latest/download/manifest.json";

/// Interval between automatic update checks (once a day).
pub const CHECK_INTERVAL: Duration = Duration::from_hours(24);

/// Files a Windows update consists of.
pub const WINDOWS_FILES: [&str; 3] = ["perde-client.exe", "WinDivert.dll", "WinDivert64.sys"];

/// One file of a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseFile {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// Parsed release manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub version: String,
    pub files: HashMap<String, ReleaseFile>,
}

/// Update errors (English, one line).
pub type UpdateError = String;

/// Parse "0.12.3" into (0, 12, 3).
#[must_use]
pub fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let clean = text.trim().trim_start_matches('v');
    let mut parts = clean.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// True when `candidate` is strictly newer than `current`.
#[must_use]
pub fn is_newer(current: &str, candidate: &str) -> bool {
    match (parse_version(current), parse_version(candidate)) {
        (Some(a), Some(b)) => b > a,
        _ => false,
    }
}

/// SHA-256 of bytes as lowercase hex.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Verify a detached Ed25519 signature (base64) of `message` with a base64 public key.
pub fn verify_signature(public_key_b64: &str, message: &[u8], signature_b64: &str) -> bool {
    let engine = base64::engine::general_purpose::STANDARD;
    let Ok(key_bytes) = engine.decode(public_key_b64) else {
        return false;
    };
    let Ok(key_array) = <[u8; 32]>::try_from(key_bytes.as_slice()) else {
        return false;
    };
    let Ok(key) = VerifyingKey::from_bytes(&key_array) else {
        return false;
    };
    let Ok(sig_bytes) = engine.decode(signature_b64.trim()) else {
        return false;
    };
    let Ok(sig_array) = <[u8; 64]>::try_from(sig_bytes.as_slice()) else {
        return false;
    };
    let signature = Signature::from_bytes(&sig_array);
    key.verify_strict(message, &signature).is_ok()
}

/// Parse the manifest JSON.
pub fn parse_manifest(text: &str) -> Result<Manifest, UpdateError> {
    let value: Value = serde_json::from_str(text).map_err(|err| format!("manifest JSON: {err}"))?;
    let version = value
        .get("version")
        .and_then(Value::as_str)
        .ok_or("manifest: missing version")?
        .to_owned();
    let files_value = value
        .get("files")
        .and_then(Value::as_object)
        .ok_or("manifest: missing files")?;
    let mut files = HashMap::new();
    for (name, entry) in files_value {
        let url = entry
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("manifest: {name} has no url"))?
            .to_owned();
        let sha256 = entry
            .get("sha256")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("manifest: {name} has no sha256"))?
            .to_ascii_lowercase();
        let size = entry.get("size").and_then(Value::as_u64).unwrap_or(0);
        files.insert(name.to_owned(), ReleaseFile { url, sha256, size });
    }
    Ok(Manifest { version, files })
}

fn http_get(url: &str) -> Result<Vec<u8>, UpdateError> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .build();
    let agent: ureq::Agent = agent.into();
    let mut response = agent
        .get(url)
        .call()
        .map_err(|err| format!("GET {url}: {err}"))?;
    response
        .body_mut()
        .read_to_vec()
        .map_err(|err| format!("read {url}: {err}"))
}

/// Fetch the manifest and its signature, verify the signature and return the
/// manifest only when its version is newer than `current_version`.
pub fn check_for_update(
    current_version: &str,
    manifest_url: &str,
) -> Result<Option<Manifest>, UpdateError> {
    let manifest_bytes = http_get(manifest_url)?;
    let signature = String::from_utf8(http_get(&format!("{manifest_url}.sig"))?)
        .map_err(|_| "signature is not UTF-8".to_owned())?;
    if !verify_signature(UPDATE_PUBLIC_KEY, &manifest_bytes, &signature) {
        return Err("manifest signature is invalid".to_owned());
    }
    let text = String::from_utf8(manifest_bytes).map_err(|_| "manifest is not UTF-8".to_owned())?;
    let manifest = parse_manifest(&text)?;
    if is_newer(current_version, &manifest.version) {
        Ok(Some(manifest))
    } else {
        Ok(None)
    }
}

/// Folder where staged update files are kept.
#[must_use]
pub fn update_dir() -> PathBuf {
    match std::env::var_os("LOCALAPPDATA") {
        Some(base) if !base.is_empty() => PathBuf::from(base).join("Perde").join("update"),
        _ => PathBuf::from(".perde-update"),
    }
}

/// Download every Windows file of `manifest` into `dir`, verifying its SHA-256.
pub fn stage_update(dir: &Path, manifest: &Manifest) -> Result<(), UpdateError> {
    std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    for name in WINDOWS_FILES {
        let file = manifest
            .files
            .get(name)
            .ok_or_else(|| format!("manifest has no {name}"))?;
        let bytes = http_get(&file.url)?;
        if sha256_hex(&bytes) != file.sha256 {
            return Err(format!("checksum mismatch for {name}"));
        }
        std::fs::write(dir.join(name), &bytes).map_err(|err| err.to_string())?;
    }
    std::fs::write(dir.join("version.txt"), &manifest.version).map_err(|err| err.to_string())?;
    Ok(())
}

/// True when a staged update waits in `dir`.
#[must_use]
pub fn has_pending_update(dir: &Path) -> bool {
    WINDOWS_FILES.iter().all(|name| dir.join(name).is_file())
}

/// Apply a staged update next to `current_exe`: the running exe is kept as
/// `perde-client.old.exe` for rollback, then the new files are copied in.
/// A failure leaves the current executable untouched.
pub fn apply_pending_update(dir: &Path, current_exe: &Path) -> Result<bool, UpdateError> {
    if !has_pending_update(dir) {
        return Ok(false);
    }
    let Some(target_dir) = current_exe.parent() else {
        return Ok(false);
    };
    if !target_dir.is_dir() {
        return Ok(false);
    }
    let current = current_exe.to_path_buf();
    let backup = target_dir.join("perde-client.old.exe");
    let staged_exe = dir.join("perde-client.exe");
    let new_bytes = std::fs::read(&staged_exe).map_err(|err| err.to_string())?;
    // Stage the new exe first; nothing on disk changes until all pieces are ready.
    let temp_exe = target_dir.join("perde-client.new.exe");
    std::fs::write(&temp_exe, &new_bytes).map_err(|err| format!("stage exe: {err}"))?;
    // Always refresh the rollback copy (an older backup would make the rename fail).
    if backup.is_file() && std::fs::remove_file(&backup).is_err() {
        let _ = std::fs::remove_file(&temp_exe);
        return Err("old backup could not be removed".to_owned());
    }
    // The running executable cannot be overwritten in place on Windows; a rename
    // of the running image is allowed, then the new image takes its name. If the
    // rename fails, the update stays staged and is retried on the next start.
    if let Err(err) = std::fs::rename(&current, &backup) {
        let _ = std::fs::remove_file(&temp_exe);
        return Err(format!("running exe could not be moved: {err}"));
    }
    if let Err(err) = std::fs::rename(&temp_exe, &current) {
        let _ = std::fs::rename(&backup, &current);
        return Err(format!("new exe could not be placed: {err}"));
    }
    // Only after the exe swap succeeded are the WinDivert files replaced; a
    // failure here rolls the exe back so the old version stays consistent.
    for name in ["WinDivert.dll", "WinDivert64.sys"] {
        let staged = dir.join(name);
        if staged.is_file() {
            let target = target_dir.join(name);
            let temp = target_dir.join(format!("{name}.new"));
            let step = std::fs::copy(&staged, &temp).and_then(|_| std::fs::rename(&temp, &target));
            if let Err(err) = step {
                let _ = std::fs::remove_file(&temp);
                let _ = std::fs::remove_file(&current);
                let _ = std::fs::rename(&backup, &current);
                return Err(format!("replace {name}: {err}"));
            }
        }
    }
    for name in WINDOWS_FILES {
        let _ = std::fs::remove_file(dir.join(name));
    }
    let _ = std::fs::remove_file(dir.join("version.txt"));
    Ok(true)
}

/// Daily check helper: true when `last_checked` is older than [`CHECK_INTERVAL`].
#[must_use]
pub fn check_due(last_checked: Option<SystemTime>, now: SystemTime) -> bool {
    match last_checked {
        None => true,
        Some(last) => now
            .duration_since(last)
            .map_or(true, |elapsed| elapsed >= CHECK_INTERVAL),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn test_keys() -> (SigningKey, String) {
        let key = SigningKey::from_bytes(&[9u8; 32]);
        let engine = base64::engine::general_purpose::STANDARD;
        let public = engine.encode(key.verifying_key().to_bytes());
        (key, public)
    }

    fn sign(key: &SigningKey, message: &[u8]) -> String {
        let engine = base64::engine::general_purpose::STANDARD;
        engine.encode(key.sign(message).to_bytes())
    }

    #[test]
    fn parses_versions_and_compares() {
        assert_eq!(parse_version("0.12.3"), Some((0, 12, 3)));
        assert_eq!(parse_version("v1.0.0"), Some((1, 0, 0)));
        assert_eq!(parse_version("0.1"), None);
        assert_eq!(parse_version("0.1.2.3"), None);
        assert_eq!(parse_version("x.y.z"), None);
        assert!(is_newer("0.1.0", "0.1.1"));
        assert!(is_newer("0.1.9", "0.2.0"));
        assert!(is_newer("0.9.9", "1.0.0"));
        assert!(!is_newer("0.1.1", "0.1.1"));
        assert!(!is_newer("0.2.0", "0.1.9"));
        assert!(!is_newer("bad", "0.2.0"));
        assert!(!is_newer("0.1.0", "bad"));
    }

    #[test]
    fn signature_verifies_with_matching_key_and_rejects_tampering() {
        let (key, public) = test_keys();
        let message = b"{\"version\":\"0.2.0\"}";
        let signature = sign(&key, message);
        assert!(verify_signature(&public, message, &signature));
        assert!(!verify_signature(&public, b"tampered", &signature));
        assert!(!verify_signature(&public, message, "not-base64!!"));
        let other = SigningKey::from_bytes(&[3u8; 32]);
        assert!(!verify_signature(&public, message, &sign(&other, message)));
        let engine = base64::engine::general_purpose::STANDARD;
        let embedded = engine.decode(UPDATE_PUBLIC_KEY).unwrap();
        assert_eq!(embedded.len(), 32);
    }

    #[test]
    fn parses_manifest_and_rejects_bad_input() {
        let text = r#"{
            "version": "0.2.0",
            "files": {
                "perde-client.exe": {"url": "https://example/a", "sha256": "ABC", "size": 3},
                "perde-relay": {"url": "https://example/b", "sha256": "def", "size": 4}
            }
        }"#;
        let manifest = parse_manifest(text).unwrap();
        assert_eq!(manifest.version, "0.2.0");
        assert_eq!(manifest.files["perde-client.exe"].sha256, "abc");
        assert_eq!(manifest.files["perde-relay"].size, 4);
        assert!(parse_manifest("not json").is_err());
        assert!(parse_manifest(r#"{"files":{}}"#).is_err());
        assert!(parse_manifest(r#"{"version":"0.2.0","files":{"a":{"sha256":"x"}}}"#).is_err());
        assert!(parse_manifest(r#"{"version":"0.2.0","files":{"a":{"url":"u"}}}"#).is_err());
    }

    #[test]
    fn sha256_hex_matches_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn check_is_due_once_a_day() {
        let now = SystemTime::now();
        assert!(check_due(None, now));
        assert!(!check_due(Some(now), now));
        assert!(!check_due(Some(now - Duration::from_secs(3600)), now));
        assert!(check_due(Some(now - Duration::from_hours(24)), now));
    }

    #[test]
    fn pending_update_needs_all_three_files_and_apply_without_pending_is_noop() {
        let dir = std::env::temp_dir().join(format!("perde-update-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!has_pending_update(&dir));
        std::fs::write(dir.join("perde-client.exe"), b"new").unwrap();
        assert!(!has_pending_update(&dir));
        std::fs::write(dir.join("WinDivert.dll"), b"dll").unwrap();
        std::fs::write(dir.join("WinDivert64.sys"), b"sys").unwrap();
        assert!(has_pending_update(&dir));
        let missing_exe = dir.join("work").join("perde-client.exe");
        assert!(!apply_pending_update(&dir, &missing_exe).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_swaps_files_and_keeps_the_previous_exe() {
        let base = std::env::temp_dir().join(format!("perde-update-apply-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("staged");
        let work = base.join("app");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let exe = work.join("perde-client.exe");
        std::fs::write(&exe, b"old-exe").unwrap();
        std::fs::write(work.join("WinDivert.dll"), b"old-dll").unwrap();
        std::fs::write(dir.join("perde-client.exe"), b"new-exe").unwrap();
        std::fs::write(dir.join("WinDivert.dll"), b"new-dll").unwrap();
        std::fs::write(dir.join("WinDivert64.sys"), b"new-sys").unwrap();
        assert!(apply_pending_update(&dir, &exe).unwrap());
        assert_eq!(std::fs::read(&exe).unwrap(), b"new-exe");
        assert_eq!(
            std::fs::read(work.join("perde-client.old.exe")).unwrap(),
            b"old-exe"
        );
        assert_eq!(
            std::fs::read(work.join("WinDivert.dll")).unwrap(),
            b"new-dll"
        );
        assert_eq!(
            std::fs::read(work.join("WinDivert64.sys")).unwrap(),
            b"new-sys"
        );
        assert!(!has_pending_update(&dir));
        // A second update refreshes the rollback copy instead of failing on it.
        std::fs::write(dir.join("perde-client.exe"), b"newer-exe").unwrap();
        std::fs::write(dir.join("WinDivert.dll"), b"newer-dll").unwrap();
        std::fs::write(dir.join("WinDivert64.sys"), b"newer-sys").unwrap();
        assert!(apply_pending_update(&dir, &exe).unwrap());
        assert_eq!(std::fs::read(&exe).unwrap(), b"newer-exe");
        assert_eq!(
            std::fs::read(work.join("perde-client.old.exe")).unwrap(),
            b"new-exe"
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
