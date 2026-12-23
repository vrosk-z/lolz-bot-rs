//! Database-backed runtime settings.

use std::collections::HashMap;

use sqlx::FromRow;

use crate::domain::i18n::Lang;
use crate::domain::settings::{
    normalize_setting, parse_utc_offset, QuietHours, SettingsValueError,
    DEFAULT_BUMP_POLL_INTERVAL, DEFAULT_SUB_POLL_INTERVAL, DEFAULT_TRACK_INTERVAL,
    DEFAULT_TRACK_PAGES, DEFAULT_UTC_OFFSET_MIN, KEY_BUMP_POLL_INTERVAL, KEY_LANG, KEY_PAUSED,
    KEY_QUIET_HOURS, KEY_SUB_POLL_INTERVAL, KEY_TRACK_INTERVAL, KEY_TRACK_PAGES, KEY_UTC_OFFSET,
};

use super::{Database, StorageError, StorageResult};

#[derive(FromRow)]
struct SettingRow {
    key: String,
    value: String,
}

/// Validated runtime settings loaded from the database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeSettings {
    /// Subscription polling interval in seconds.
    pub sub_poll_interval_sec: i64,
    /// Listing tracker interval in seconds.
    pub track_interval_sec: i64,
    /// Listing pages tracked per forum.
    pub track_pages: i64,
    /// Bumper re-check interval in seconds.
    pub bump_poll_interval_sec: i64,
    /// Quiet hours in the configured UTC offset, when enabled.
    pub quiet_hours: Option<QuietHours>,
    /// Display UTC offset in minutes.
    pub utc_offset_min: i64,
    /// Whether background notifications are paused.
    pub paused: bool,
    /// Active bot interface language.
    pub lang: Lang,
}

impl Default for RuntimeSettings {
    fn default() -> Self {
        Self {
            sub_poll_interval_sec: DEFAULT_SUB_POLL_INTERVAL,
            track_interval_sec: DEFAULT_TRACK_INTERVAL,
            track_pages: DEFAULT_TRACK_PAGES,
            bump_poll_interval_sec: DEFAULT_BUMP_POLL_INTERVAL,
            quiet_hours: None,
            utc_offset_min: DEFAULT_UTC_OFFSET_MIN,
            paused: false,
            lang: Lang::Ru,
        }
    }
}

/// Setting update failure.
#[derive(Debug, thiserror::Error)]
pub enum SettingUpdateError {
    /// Value failed domain validation.
    #[error(transparent)]
    Value(#[from] SettingsValueError),
    /// Database failure.
    #[error(transparent)]
    Storage(#[from] StorageError),
}

impl Database {
    /// Read a raw setting value.
    pub async fn get_setting(&self, key: &str) -> StorageResult<Option<String>> {
        let row: Option<(String,)> = sqlx::query_as("SELECT value FROM settings WHERE key = ?")
            .bind(key)
            .fetch_optional(self.pool())
            .await?;
        Ok(row.map(|(value,)| value))
    }

    /// Write a raw setting value.
    pub async fn set_setting(&self, key: &str, value: &str, now: i64) -> StorageResult<()> {
        sqlx::query(
            "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, ?) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        )
        .bind(key)
        .bind(value)
        .bind(now)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Validate and store a user-editable setting, returning its normalized value.
    pub async fn set_setting_validated(
        &self,
        key: &str,
        raw: &str,
        now: i64,
    ) -> Result<String, SettingUpdateError> {
        let normalized = normalize_setting(key, raw)?;
        self.set_setting(key, &normalized, now).await?;
        Ok(normalized)
    }

    /// Set the global notification pause flag.
    pub async fn set_paused(&self, paused: bool, now: i64) -> StorageResult<()> {
        self.set_setting(KEY_PAUSED, if paused { "1" } else { "0" }, now)
            .await
    }

    /// Set the interface language (`ru`/`en`).
    pub async fn set_lang(&self, lang: Lang, now: i64) -> StorageResult<()> {
        self.set_setting(KEY_LANG, lang.as_str(), now).await
    }

    /// Load and validate all runtime settings.
    pub async fn runtime_settings(&self) -> StorageResult<RuntimeSettings> {
        let rows: Vec<SettingRow> = sqlx::query_as("SELECT key, value FROM settings")
            .fetch_all(self.pool())
            .await?;
        let map: HashMap<String, String> =
            rows.into_iter().map(|row| (row.key, row.value)).collect();
        let int_setting = |key: &str, default: i64, min: i64, max: i64| -> StorageResult<i64> {
            let Some(raw) = map.get(key) else {
                return Ok(default);
            };
            let value = raw
                .trim()
                .parse::<i64>()
                .map_err(|_| StorageError::InvalidData("setting is not an integer"))?;
            if value < min || value > max {
                return Err(StorageError::InvalidData("setting is out of range"));
            }
            Ok(value)
        };
        let quiet_hours = match map.get(KEY_QUIET_HOURS) {
            None => None,
            Some(raw) => QuietHours::parse(raw)
                .map_err(|_| StorageError::InvalidData("quiet_hours is invalid"))?,
        };
        let paused = match map.get(KEY_PAUSED).map(String::as_str) {
            None | Some("0") => false,
            Some("1") => true,
            Some(_) => return Err(StorageError::InvalidData("paused must be 0 or 1")),
        };
        let lang = match map.get(KEY_LANG) {
            None => Lang::Ru,
            Some(raw) => {
                Lang::parse(raw).map_err(|_| StorageError::InvalidData("lang must be ru or en"))?
            }
        };
        let utc_offset_min = match map.get(KEY_UTC_OFFSET) {
            None => DEFAULT_UTC_OFFSET_MIN,
            Some(raw) => parse_utc_offset(raw)
                .map_err(|_| StorageError::InvalidData("utc_offset_min is invalid"))?,
        };
        Ok(RuntimeSettings {
            sub_poll_interval_sec: int_setting(
                KEY_SUB_POLL_INTERVAL,
                DEFAULT_SUB_POLL_INTERVAL,
                60,
                3600,
            )?,
            track_interval_sec: int_setting(KEY_TRACK_INTERVAL, DEFAULT_TRACK_INTERVAL, 60, 3600)?,
            track_pages: int_setting(KEY_TRACK_PAGES, DEFAULT_TRACK_PAGES, 1, 5)?,
            bump_poll_interval_sec: int_setting(
                KEY_BUMP_POLL_INTERVAL,
                DEFAULT_BUMP_POLL_INTERVAL,
                30,
                3600,
            )?,
            quiet_hours,
            utc_offset_min,
            paused,
            lang,
        })
    }
}
