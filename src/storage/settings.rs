//! Database-backed runtime settings.

use std::collections::HashMap;

use sqlx::FromRow;

use crate::domain::settings::{
    normalize_setting, QuietHours, SettingsValueError, DEFAULT_BUMP_POLL_INTERVAL,
    DEFAULT_PM_POLL_INTERVAL, DEFAULT_SUB_POLL_INTERVAL, DEFAULT_TRACK_INTERVAL,
    DEFAULT_TRACK_PAGES, KEY_BUMP_POLL_INTERVAL, KEY_PAUSED, KEY_PM_ALERTS, KEY_PM_POLL_INTERVAL,
    KEY_QUIET_HOURS, KEY_SUB_POLL_INTERVAL, KEY_TRACK_INTERVAL, KEY_TRACK_PAGES,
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
    /// Quiet hours in MSK, when enabled.
    pub quiet_hours: Option<QuietHours>,
    /// Whether background notifications are paused.
    pub paused: bool,
    /// PM polling interval in seconds.
    pub pm_poll_interval_sec: i64,
    /// Whether private message notifications are enabled.
    pub pm_alerts: bool,
}

impl Default for RuntimeSettings {
    fn default() -> Self {
        Self {
            sub_poll_interval_sec: DEFAULT_SUB_POLL_INTERVAL,
            track_interval_sec: DEFAULT_TRACK_INTERVAL,
            track_pages: DEFAULT_TRACK_PAGES,
            bump_poll_interval_sec: DEFAULT_BUMP_POLL_INTERVAL,
            quiet_hours: None,
            paused: false,
            pm_poll_interval_sec: DEFAULT_PM_POLL_INTERVAL,
            pm_alerts: true,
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
        let pm_alerts = match map.get(KEY_PM_ALERTS).map(String::as_str) {
            None | Some("on") | Some("1") => true,
            Some("off") | Some("0") => false,
            Some(_) => return Err(StorageError::InvalidData("pm_alerts must be on or off")),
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
            paused,
            pm_poll_interval_sec: int_setting(
                KEY_PM_POLL_INTERVAL,
                DEFAULT_PM_POLL_INTERVAL,
                30,
                3600,
            )?,
            pm_alerts,
        })
    }
}
