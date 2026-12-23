//! Startup configuration loaded from `.env` and environment variables.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use secrecy::SecretString;
use url::Url;

/// Default Lolzteam forum API origin.
pub const DEFAULT_LOLZ_API_BASE_URL: &str = "https://prod-api.lolz.live";
/// Default Telegram Bot API origin.
pub const DEFAULT_TG_API_BASE_URL: &str = "https://api.telegram.org";
/// Default SQLite database path.
pub const DEFAULT_DB_PATH: &str = "data/lolz-bot.db";

/// Configuration failure with sanitized messages.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// Required variable was absent or empty.
    #[error("missing required environment variable {0}")]
    Missing(&'static str),
    /// Variable was present but invalid.
    #[error("invalid value for {variable}: {rule}")]
    Invalid {
        /// Environment variable name.
        variable: &'static str,
        /// Rule that was violated, without echoing the value.
        rule: &'static str,
    },
    /// Explicit env file could not be loaded.
    #[error("could not load env file")]
    EnvFile,
}

/// Validated runtime configuration. `Debug` redacts secrets.
pub struct Config {
    /// Owner Telegram user id (private chat id).
    pub admin_id: i64,
    /// Telegram bot token.
    pub tg_bot_token: SecretString,
    /// Lolzteam API bearer token.
    pub lolz_api_token: SecretString,
    /// SQLite database path.
    pub db_path: PathBuf,
    /// Lolzteam API base URL.
    pub lolz_api_base_url: String,
    /// Telegram Bot API base URL.
    pub tg_api_base_url: String,
    /// Tracing filter string.
    pub log_level: String,
}

impl fmt::Debug for Config {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Config")
            .field("admin_id", &self.admin_id)
            .field("tg_bot_token", &"<redacted>")
            .field("lolz_api_token", &"<redacted>")
            .field("db_path", &self.db_path)
            .field("lolz_api_base_url", &self.lolz_api_base_url)
            .field("tg_api_base_url", &self.tg_api_base_url)
            .field("log_level", &self.log_level)
            .finish()
    }
}

fn invalid(variable: &'static str, rule: &'static str) -> ConfigError {
    ConfigError::Invalid { variable, rule }
}

fn optional<'a>(map: &'a BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    map.get(key)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
}

fn required<'a>(
    map: &'a BTreeMap<String, String>,
    key: &'static str,
) -> Result<&'a str, ConfigError> {
    optional(map, key).ok_or(ConfigError::Missing(key))
}

fn validate_base_url(raw: &str, variable: &'static str) -> Result<String, ConfigError> {
    let url = Url::parse(raw).map_err(|_| invalid(variable, "must be an http(s) URL"))?;
    let Some(host) = url.host_str() else {
        return Err(invalid(variable, "must be an http(s) URL"));
    };
    if !matches!(url.scheme(), "http" | "https") {
        return Err(invalid(variable, "must be an http(s) URL"));
    }
    if url.scheme() == "http"
        && !(host.eq_ignore_ascii_case("localhost")
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback()))
    {
        return Err(invalid(variable, "must use https except loopback"));
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !matches!(url.path(), "" | "/")
    {
        return Err(invalid(variable, "must be a bare origin URL"));
    }
    Ok(raw.trim_end_matches('/').to_owned())
}

impl Config {
    /// Load `.env` (optional unless `env_path` is given) and environment variables.
    pub fn load(env_path: Option<&Path>) -> Result<Self, ConfigError> {
        match env_path {
            Some(path) => {
                dotenvy::from_path(path).map_err(|_| ConfigError::EnvFile)?;
            }
            None => match dotenvy::dotenv() {
                Ok(_) => {}
                Err(error) if error.not_found() => {}
                Err(_) => return Err(ConfigError::EnvFile),
            },
        }
        let map: BTreeMap<String, String> = std::env::vars().collect();
        Self::from_map(&map)
    }

    /// Validate configuration from a variable map.
    pub fn from_map(map: &BTreeMap<String, String>) -> Result<Self, ConfigError> {
        let admin_raw = required(map, "ADMIN_ID")?;
        let admin_id = admin_raw
            .parse::<i64>()
            .map_err(|_| invalid("ADMIN_ID", "must be a positive integer"))?;
        if admin_id <= 0 {
            return Err(invalid("ADMIN_ID", "must be a positive integer"));
        }

        let tg_bot_token = required(map, "TG_BOT_TOKEN")?;
        if tg_bot_token.chars().any(char::is_whitespace) {
            return Err(invalid("TG_BOT_TOKEN", "must not contain whitespace"));
        }
        let lolz_api_token = required(map, "LOLZ_API_TOKEN")?;
        if lolz_api_token.chars().any(char::is_whitespace) {
            return Err(invalid("LOLZ_API_TOKEN", "must not contain whitespace"));
        }

        let db_path =
            optional(map, "DB_PATH").map_or_else(|| PathBuf::from(DEFAULT_DB_PATH), PathBuf::from);
        if db_path.as_os_str().is_empty() {
            return Err(invalid("DB_PATH", "must not be empty"));
        }

        let lolz_api_base_url = match optional(map, "LOLZ_API_BASE_URL") {
            Some(raw) => validate_base_url(raw, "LOLZ_API_BASE_URL")?,
            None => DEFAULT_LOLZ_API_BASE_URL.to_owned(),
        };
        let tg_api_base_url = match optional(map, "TG_API_BASE_URL") {
            Some(raw) => validate_base_url(raw, "TG_API_BASE_URL")?,
            None => DEFAULT_TG_API_BASE_URL.to_owned(),
        };
        let log_level = optional(map, "LOG_LEVEL").unwrap_or("info").to_owned();

        Ok(Self {
            admin_id,
            tg_bot_token: SecretString::from(tg_bot_token.to_owned()),
            lolz_api_token: SecretString::from(lolz_api_token.to_owned()),
            db_path,
            lolz_api_base_url,
            tg_api_base_url,
            log_level,
        })
    }
}
