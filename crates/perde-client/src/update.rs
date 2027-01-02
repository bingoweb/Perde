//! Signed automatic update: checks the latest GitHub Release manifest, verifies the
//! Ed25519 signature with the embedded public key, downloads each file to the
//! `update` folder beside the program with a SHA-256 check. The window installs
//! it at once and restarts Perde. What could not be installed is tried again after
//! the next check and at the next start.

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

/// Interval between automatic update checks: a release is installed within minutes.
pub const CHECK_INTERVAL: Duration = Duration::from_mins(5);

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

/// Largest file that is fetched. The library stops at 10 MiB by itself, which kept
/// every Perde up to 0.1.26 from fetching a larger one.
const MAX_DOWNLOAD: u64 = 64 * 1024 * 1024;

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
        .with_config()
        .limit(MAX_DOWNLOAD)
        .read_to_vec()
        .map_err(|err| format!("read {url}: {err}"))
}

pub struct SignedRelease {
    manifest: Manifest,
    bytes: Vec<u8>,
    signature: String,
}

impl SignedRelease {
    #[must_use]
    pub fn version(&self) -> &str {
        &self.manifest.version
    }
}

/// An update whose files are in place and can still be taken back.
#[derive(Debug)]
pub struct Installed {
    pub version: String,
    /// Destination, kept previous file, and whether there was one.
    swapped: Vec<(PathBuf, PathBuf, bool)>,
}

impl Installed {
    /// Put the previous files back. A new one is moved aside, not deleted: the
    /// successor's watchdog may still run it.
    pub fn revert(self) -> Result<(), UpdateError> {
        let mut failures = Vec::new();
        for (dest, backup, existed) in self.swapped.into_iter().rev() {
            if let Err(err) = put_back(&dest, &backup, existed) {
                failures.push(format!("{}: {err}", dest.display()));
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(format!("revert failed: {failures:?}"))
        }
    }
}

fn put_back(dest: &Path, backup: &Path, existed: bool) -> std::io::Result<()> {
    if dest.try_exists()? {
        let mut aside = dest.as_os_str().to_owned();
        aside.push(".failed");
        let _ = std::fs::remove_file(&aside);
        std::fs::rename(dest, &aside)?;
    }
    if existed {
        std::fs::rename(backup, dest)?;
    }
    Ok(())
}

/// Where the reason of a failed update is kept.
fn failure_note() -> PathBuf {
    crate::watchdog::state_dir().join("update-error.txt")
}

/// Keep why an update was not installed, for the next diagnosis.
pub fn note_failure(reason: &str) {
    let _ = std::fs::create_dir_all(crate::watchdog::state_dir());
    let _ = std::fs::write(failure_note(), reason);
}

/// A later update worked: an old reason would only mislead.
pub fn clear_failure() {
    let _ = std::fs::remove_file(failure_note());
}

/// Fetch the manifest and its signature, verify the signature and return the
/// manifest only when its version is newer than `current_version`.
pub fn check_for_update(
    current_version: &str,
    manifest_url: &str,
) -> Result<Option<SignedRelease>, UpdateError> {
    let manifest_bytes = http_get(manifest_url)?;
    let signature = String::from_utf8(http_get(&format!("{manifest_url}.sig"))?)
        .map_err(|_| "signature is not UTF-8".to_owned())?;
    if !verify_signature(UPDATE_PUBLIC_KEY, &manifest_bytes, &signature) {
        return Err("manifest signature is invalid".to_owned());
    }
    let text =
        std::str::from_utf8(&manifest_bytes).map_err(|_| "manifest is not UTF-8".to_owned())?;
    let manifest = parse_manifest(text)?;
    if is_newer(current_version, &manifest.version) {
        Ok(Some(SignedRelease {
            manifest,
            bytes: manifest_bytes,
            signature,
        }))
    } else {
        Ok(None)
    }
}

/// Folder where staged update files are kept.
/// Beside the program, so nothing without administrator rights can redirect what
/// an elevated Perde writes.
#[must_use]
pub fn update_dir() -> PathBuf {
    crate::paths::program_dir().join("update")
}

/// Download every Windows file of `manifest` into `dir`, verifying its SHA-256.
pub fn stage_update(dir: &Path, release: &SignedRelease) -> Result<(), UpdateError> {
    let manifest = &release.manifest;
    let staging = dir.join(format!("staging-{}", std::process::id()));
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    for name in WINDOWS_FILES {
        let file = manifest
            .files
            .get(name)
            .ok_or_else(|| format!("manifest has no {name}"))?;
        let bytes = http_get(&file.url)?;
        if bytes.len() as u64 != file.size || sha256_hex(&bytes) != file.sha256 {
            return Err(format!("checksum mismatch for {name}"));
        }
        std::fs::write(staging.join(name), &bytes).map_err(|err| err.to_string())?;
    }
    std::fs::write(staging.join("manifest.json"), &release.bytes).map_err(|e| e.to_string())?;
    std::fs::write(staging.join("manifest.json.sig"), &release.signature)
        .map_err(|e| e.to_string())?;
    // The signature is the commit marker. Never publish it before the payload.
    let marker = dir.join("manifest.json.sig");
    if marker.exists() {
        std::fs::remove_file(&marker).map_err(|e| e.to_string())?;
    }
    for name in WINDOWS_FILES
        .into_iter()
        .chain(["manifest.json", "manifest.json.sig"])
    {
        std::fs::rename(staging.join(name), dir.join(name)).map_err(|e| e.to_string())?;
    }
    let _ = std::fs::remove_dir(staging);
    Ok(())
}

#[must_use]
pub fn has_pending_update(dir: &Path) -> bool {
    WINDOWS_FILES
        .into_iter()
        .chain(["manifest.json", "manifest.json.sig"])
        .all(|name| dir.join(name).is_file())
}

/// Put a staged release in place of the running program; `None` when there is
/// none that would change a file.
pub fn apply_pending_update(
    dir: &Path,
    current_exe: &Path,
) -> Result<Option<Installed>, UpdateError> {
    apply_signed(dir, current_exe, UPDATE_PUBLIC_KEY)
}

fn apply_signed(dir: &Path, current: &Path, key: &str) -> Result<Option<Installed>, UpdateError> {
    use std::fs;
    if !has_pending_update(dir) || !current.is_file() {
        return Ok(None);
    }
    let root = current.parent().ok_or("missing install directory")?;
    let raw = fs::read(dir.join("manifest.json")).map_err(|e| e.to_string())?;
    let sig = fs::read_to_string(dir.join("manifest.json.sig")).map_err(|e| e.to_string())?;
    if !verify_signature(key, &raw, &sig) {
        return Err("invalid staged signature".into());
    }
    let manifest = parse_manifest(std::str::from_utf8(&raw).map_err(|e| e.to_string())?)?;
    if !is_newer(env!("CARGO_PKG_VERSION"), &manifest.version) {
        return Ok(None);
    }
    let mut replacements = Vec::new();
    for name in WINDOWS_FILES {
        let file = manifest.files.get(name).ok_or("incomplete release")?;
        let bytes = fs::read(dir.join(name)).map_err(|e| e.to_string())?;
        if bytes.len() as u64 != file.size || sha256_hex(&bytes) != file.sha256 {
            return Err(format!("staged file mismatch: {name}"));
        }
        let dest = if name == WINDOWS_FILES[0] {
            current.to_owned()
        } else {
            root.join(name)
        };
        if fs::read(&dest).is_ok_and(|old| old == bytes) {
            continue;
        }
        let backup = if name == WINDOWS_FILES[0] {
            root.join("perde-client.old.exe")
        } else {
            root.join(format!("{name}.old"))
        };
        replacements.push((dest, backup, bytes));
    }
    if replacements.is_empty() {
        // A restart would change nothing, and the next check would ask for it again.
        discard(dir);
        return Ok(None);
    }
    // Prepare verified bytes on the installation volume before moving originals.
    let temp = root.join(format!(".perde-{}", std::process::id()));
    fs::create_dir(&temp).map_err(|e| e.to_string())?;
    let mut moved = Vec::new();
    let result = (|| -> std::io::Result<()> {
        for (i, (_, _, bytes)) in replacements.iter().enumerate() {
            fs::write(temp.join(i.to_string()), bytes)?;
        }
        for (i, (dest, backup, _)) in replacements.iter().enumerate() {
            let existed = dest.try_exists()?;
            if existed {
                if !dest.is_file() {
                    return Err(std::io::Error::other("invalid destination"));
                }
                if backup.try_exists()? {
                    fs::remove_file(backup)?;
                }
                fs::rename(dest, backup)?;
            }
            moved.push((dest, backup, existed));
            fs::rename(temp.join(i.to_string()), dest)?;
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(temp);
    if let Err(err) = result {
        let mut failures = Vec::new();
        for (dest, backup, existed) in moved.into_iter().rev() {
            let restored = if existed {
                fs::rename(backup, dest)
            } else if dest.exists() {
                fs::remove_file(dest)
            } else {
                Ok(())
            };
            if let Err(e) = restored {
                failures.push(e.to_string());
            }
        }
        return Err(format!(
            "update failed: {err}, restore failures: {failures:?}"
        ));
    }
    discard(dir);
    let swapped = moved
        .into_iter()
        .map(|(dest, backup, existed)| (dest.clone(), backup.clone(), existed))
        .collect();
    Ok(Some(Installed {
        version: manifest.version,
        swapped,
    }))
}

/// Remove a staged update, the commit marker first.
fn discard(dir: &Path) {
    let _ = std::fs::remove_file(dir.join("manifest.json.sig"));
    for name in WINDOWS_FILES.into_iter().chain(["manifest.json"]) {
        let _ = std::fs::remove_file(dir.join(name));
    }
}

/// Check helper: true when `last_checked` is older than [`CHECK_INTERVAL`].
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
    fn a_new_release_is_noticed_within_minutes() {
        let now = SystemTime::now();
        assert!(check_due(None, now));
        assert!(!check_due(Some(now), now));
        assert!(!check_due(Some(now - Duration::from_mins(4)), now));
        assert!(check_due(Some(now - Duration::from_mins(5)), now));
    }

    /// A successor that does not start must leave the working version behind.
    #[test]
    fn an_update_can_be_taken_back() {
        let base = std::env::temp_dir().join(format!("perde-update-back-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("staged");
        let work = base.join("app");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        for name in WINDOWS_FILES {
            std::fs::write(dir.join(name), b"new").unwrap();
        }
        let exe = work.join("perde-client.exe");
        std::fs::write(&exe, b"old-exe").unwrap();
        std::fs::write(work.join("WinDivert.dll"), b"old-dll").unwrap();
        let key = seal(&dir);
        let installed = apply_signed(&dir, &exe, &key).unwrap().unwrap();
        assert_eq!(installed.version, "99.1.1");
        installed.revert().unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"old-exe");
        assert_eq!(
            std::fs::read(work.join("WinDivert.dll")).unwrap(),
            b"old-dll"
        );
        // There was no driver before, so none stays.
        assert!(!work.join("WinDivert64.sys").exists());
        assert_eq!(
            std::fs::read(work.join("perde-client.exe.failed")).unwrap(),
            b"new"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// An update is installed at once by restarting, so a release that changes
    /// no file must not ask for one: it would repeat for ever.
    #[test]
    fn a_release_with_the_same_files_asks_for_no_restart() {
        let base = std::env::temp_dir().join(format!("perde-update-same-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("staged");
        let work = base.join("app");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        for name in WINDOWS_FILES {
            std::fs::write(dir.join(name), name).unwrap();
            std::fs::write(work.join(name), name).unwrap();
        }
        let key = seal(&dir);
        let exe = work.join("perde-client.exe");
        assert!(apply_signed(&dir, &exe, &key).unwrap().is_none());
        assert!(!has_pending_update(&dir));
        let _ = std::fs::remove_dir_all(&base);
    }

    fn seal(dir: &Path) -> String {
        let (key, public) = test_keys();
        let mut files = serde_json::Map::new();
        for name in WINDOWS_FILES {
            let bytes = std::fs::read(dir.join(name)).unwrap();
            files.insert(name.into(),serde_json::json!({"size":bytes.len(),"url":"https://example.invalid","sha256":sha256_hex(&bytes)}));
        }
        let bytes =
            serde_json::to_vec(&serde_json::json!({"version":"99.1.1","files":files})).unwrap();
        std::fs::write(dir.join("manifest.json.sig"), sign(&key, &bytes)).unwrap();
        std::fs::write(dir.join("manifest.json"), bytes).unwrap();
        public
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
        assert!(!has_pending_update(&dir));
        seal(&dir);
        assert!(has_pending_update(&dir));
        let missing_exe = dir.join("work").join("perde-client.exe");
        assert!(apply_pending_update(&dir, &missing_exe).unwrap().is_none());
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
        let key = seal(&dir);
        std::fs::write(dir.join("WinDivert64.sys"), b"changed").unwrap();
        assert!(apply_signed(&dir, &exe, &key).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"old-exe");
        std::fs::write(dir.join("WinDivert64.sys"), b"new-sys").unwrap();
        let blocked = work.join("WinDivert64.sys");
        std::fs::create_dir(&blocked).unwrap();
        assert!(apply_signed(&dir, &exe, &key).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"old-exe");
        assert_eq!(
            std::fs::read(work.join("WinDivert.dll")).unwrap(),
            b"old-dll"
        );
        std::fs::remove_dir(blocked).unwrap();
        assert!(apply_signed(&dir, &exe, &key).unwrap().is_some());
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
        assert!(apply_signed(&dir, &exe, &seal(&dir)).unwrap().is_some());
        assert_eq!(std::fs::read(&exe).unwrap(), b"newer-exe");
        assert_eq!(
            std::fs::read(work.join("perde-client.old.exe")).unwrap(),
            b"new-exe"
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
