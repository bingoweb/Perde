//! Persistent client configuration in %APPDATA%\\Perde\\config.json.

use crate::text;
use std::fmt;
use std::path::{Path, PathBuf};

/// Stored configuration: tunnel endpoint, token and the two behaviour switches.
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    pub server_url: String,
    pub token: String,
    /// Block outbound traffic while the tunnel is not connected (default on).
    pub kill_switch: bool,
    /// Start Perde with Windows at logon (default on).
    pub auto_start: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server_url: String::new(),
            token: String::new(),
            kill_switch: true,
            auto_start: true,
        }
    }
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("server_url", &self.server_url)
            .field(
                "token",
                &if self.token.is_empty() {
                    ""
                } else {
                    "<redacted>"
                },
            )
            .field("kill_switch", &self.kill_switch)
            .field("auto_start", &self.auto_start)
            .finish()
    }
}

/// Why the settings form cannot be saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationError {
    ServerUrl,
    TokenEmpty,
}

impl ValidationError {
    /// Turkish message shown under the form.
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Self::ServerUrl => text::ERROR_SERVER_URL,
            Self::TokenEmpty => text::ERROR_TOKEN_EMPTY,
        }
    }
}

/// Validate the settings form (server address first, then token).
pub fn validate(server_url: &str, token: &str) -> Result<(), ValidationError> {
    if !server_url.starts_with("wss://") || server_url.len() <= "wss://".len() {
        return Err(ValidationError::ServerUrl);
    }
    if token.trim().is_empty() {
        return Err(ValidationError::TokenEmpty);
    }
    Ok(())
}

/// Folder that holds config.json: %APPDATA%\\Perde.
#[must_use]
pub fn config_dir() -> PathBuf {
    match std::env::var_os("APPDATA") {
        Some(base) if !base.is_empty() => PathBuf::from(base).join("Perde"),
        _ => PathBuf::from(".perde"),
    }
}

/// Full path of config.json.
#[must_use]
pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

/// Load the configuration. A missing file gives defaults; a corrupt file is moved to
/// config.json.bak and defaults are returned.
#[must_use]
pub fn load_from(path: &Path) -> Config {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Config::default();
    };
    match parse(&text) {
        Some(config) => config,
        None => {
            let mut backup = path.to_path_buf();
            backup.set_extension("json.bak");
            let _ = std::fs::rename(path, &backup);
            Config::default()
        }
    }
}

fn parse(text: &str) -> Option<Config> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    let server_url = object.get("server_url")?.as_str()?.to_owned();
    let token = object.get("token")?.as_str()?.to_owned();
    validate(&server_url, &token).ok()?;
    // Files written before the switches existed load with both switches on.
    let kill_switch = object
        .get("kill_switch")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    let auto_start = object
        .get("auto_start")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    Some(Config {
        server_url,
        token,
        kill_switch,
        auto_start,
    })
}

/// Save the configuration, creating the folder when needed.
pub fn save_to(path: &Path, config: &Config) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let body = serde_json::json!({
        "server_url": config.server_url,
        "token": config.token,
        "kill_switch": config.kill_switch,
        "auto_start": config.auto_start,
    });
    let pretty = serde_json::to_string_pretty(&body).map_err(|err| err.to_string())?;
    validate(&config.server_url, &config.token).map_err(|e| e.message().to_owned())?;
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = std::fs::File::create_new(&temp).map_err(|e| e.to_string())?;
    let result =
        std::io::Write::write_all(&mut file, pretty.as_bytes()).and_then(|_| file.sync_all());
    drop(file);
    result
        .and_then(|_| std::fs::rename(&temp, path))
        .map_err(|err| {
            let _ = std::fs::remove_file(temp);
            err.to_string()
        })
}

#[cfg(test)]
mod tests {
    #[test]
    fn failed_save_keeps_the_existing_file() {
        let dir = std::env::temp_dir().join(format!("perde-atomic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let config = super::Config {
            server_url: "wss://example.org".into(),
            token: "local".into(),
            ..Default::default()
        };
        super::save_to(&path, &config).unwrap();
        assert!(super::save_to(&path, &super::Config::default()).is_err());
        assert_eq!(super::load_from(&path), config);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_saved_config_is_rejected() {
        assert!(super::parse(r#"{"server_url":"ws://invalid","token":"x"}"#).is_none());
    }
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("perde-test-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = temp_dir("missing");
        let config = load_from(&dir.join("config.json"));
        assert_eq!(config, Config::default());
        assert!(config.server_url.is_empty());
        assert!(config.token.is_empty());
    }

    #[test]
    fn round_trip_saves_and_reloads() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("Perde").join("config.json");
        let config = Config {
            server_url: "wss://perde.example/tunnel".to_owned(),
            token: "gizli-anahtar".to_owned(),
            kill_switch: false,
            auto_start: true,
        };
        save_to(&path, &config).expect("save");
        assert_eq!(load_from(&path), config);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn older_file_without_switches_loads_with_both_on() {
        let dir = temp_dir("older");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{"server_url":"wss://perde.example/tunnel","token":"tok"}"#,
        )
        .unwrap();
        let config = load_from(&path);
        assert!(config.kill_switch);
        assert!(config.auto_start);
        assert_eq!(config.server_url, "wss://perde.example/tunnel");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn defaults_turn_both_switches_on() {
        let config = Config::default();
        assert!(config.kill_switch);
        assert!(config.auto_start);
    }

    #[test]
    fn corrupt_file_is_backed_up_and_defaults_return() {
        let dir = temp_dir("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, "{ not json").unwrap();
        let config = load_from(&path);
        assert_eq!(config, Config::default());
        assert!(!path.exists());
        assert!(dir.join("config.json.bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn debug_never_shows_the_token() {
        let config = Config {
            server_url: "wss://x/tunnel".to_owned(),
            token: "cok-gizli".to_owned(),
            ..Config::default()
        };
        let rendered = format!("{config:?}");
        assert!(!rendered.contains("cok-gizli"));
        assert!(rendered.contains("redacted"));
    }

    #[test]
    fn validates_form_fields() {
        assert_eq!(validate("", "tok"), Err(ValidationError::ServerUrl));
        assert_eq!(
            validate("https://x/tunnel", "tok"),
            Err(ValidationError::ServerUrl)
        );
        assert_eq!(validate("wss://", "tok"), Err(ValidationError::ServerUrl));
        assert_eq!(
            validate("wss://perde.example/tunnel", ""),
            Err(ValidationError::TokenEmpty)
        );
        assert_eq!(
            validate("wss://perde.example/tunnel", "   "),
            Err(ValidationError::TokenEmpty)
        );
        assert_eq!(validate("wss://perde.example/tunnel", "tok"), Ok(()));
        assert_eq!(ValidationError::ServerUrl.message(), text::ERROR_SERVER_URL);
        assert_eq!(
            ValidationError::TokenEmpty.message(),
            text::ERROR_TOKEN_EMPTY
        );
    }
}
