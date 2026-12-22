//! Runtime settings stored in the database and editable from Telegram.

use super::subscription::WatchEvents;

/// Setting keys editable through `/settings set`.
pub const KEY_SUB_POLL_INTERVAL: &str = "sub_poll_interval_sec";
/// Setting key for the listing tracker interval.
pub const KEY_TRACK_INTERVAL: &str = "track_interval_sec";
/// Setting key for the number of listing pages tracked per forum.
pub const KEY_TRACK_PAGES: &str = "track_pages";
/// Setting key for how often the bumper re-checks unknown cooldown states.
pub const KEY_BUMP_POLL_INTERVAL: &str = "bump_poll_interval_sec";
/// Setting key for MSK quiet hours (`off` or `HH:MM-HH:MM`).
pub const KEY_QUIET_HOURS: &str = "quiet_hours";
/// Setting key for the global notification pause flag (`0`/`1`).
pub const KEY_PAUSED: &str = "paused";
/// Setting key for the PM poll interval.
pub const KEY_PM_POLL_INTERVAL: &str = "pm_poll_interval_sec";
/// Setting key for private message notifications (`on`/`off`).
pub const KEY_PM_ALERTS: &str = "pm_alerts";

/// Default subscription polling interval in seconds.
pub const DEFAULT_SUB_POLL_INTERVAL: i64 = 180;
/// Default listing tracker interval in seconds.
pub const DEFAULT_TRACK_INTERVAL: i64 = 300;
/// Default listing pages per forum.
pub const DEFAULT_TRACK_PAGES: i64 = 3;
/// Default bumper re-check interval in seconds.
pub const DEFAULT_BUMP_POLL_INTERVAL: i64 = 60;
/// Default PM polling interval in seconds.
pub const DEFAULT_PM_POLL_INTERVAL: i64 = 60;

/// Alert modes for competitor bumps in a tracked forum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertMode {
    /// No competitor bump alerts.
    Off,
    /// Alert only when a thread rises above the owner's best thread or into the top 10.
    Above,
    /// Alert on every detected bump.
    All,
}

impl AlertMode {
    /// Parse a stored or user-supplied mode.
    pub fn parse(raw: &str) -> Result<Self, SettingsValueError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" => Ok(Self::Off),
            "above" => Ok(Self::Above),
            "all" => Ok(Self::All),
            _ => Err(SettingsValueError("режим алертов: off, above или all")),
        }
    }

    /// Database representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Above => "above",
            Self::All => "all",
        }
    }

    /// Cycle order used by inline buttons.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::Above,
            Self::Above => Self::All,
            Self::All => Self::Off,
        }
    }

    /// Russian label for views.
    #[must_use]
    pub const fn label_ru(self) -> &'static str {
        match self {
            Self::Off => "выкл",
            Self::Above => "выше меня / топ-10",
            Self::All => "все",
        }
    }
}

/// Invalid setting value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct SettingsValueError(pub &'static str);

/// MSK quiet hours window. Windows crossing midnight are supported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuietHours {
    /// Start minute of day (inclusive), `0..1440`.
    pub start_min: u16,
    /// End minute of day (exclusive), `0..1440`.
    pub end_min: u16,
}

impl QuietHours {
    /// Parse `off` or `HH:MM-HH:MM`.
    pub fn parse(raw: &str) -> Result<Option<Self>, SettingsValueError> {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("off") {
            return Ok(None);
        }
        let (start, end) = trimmed
            .split_once('-')
            .ok_or(SettingsValueError("тихие часы: off или HH:MM-HH:MM"))?;
        let start_min = parse_hhmm(start)?;
        let end_min = parse_hhmm(end)?;
        if start_min == end_min {
            return Err(SettingsValueError(
                "начало и конец тихих часов должны отличаться",
            ));
        }
        Ok(Some(Self { start_min, end_min }))
    }

    /// Whether the given minute of day falls inside the quiet window.
    #[must_use]
    pub const fn contains(self, minute_of_day: u16) -> bool {
        if self.start_min < self.end_min {
            minute_of_day >= self.start_min && minute_of_day < self.end_min
        } else {
            minute_of_day >= self.start_min || minute_of_day < self.end_min
        }
    }

    /// Seconds from the given minute of day until the quiet window ends.
    #[must_use]
    pub const fn seconds_until_end(self, minute_of_day: u16) -> i64 {
        let remaining_min = if minute_of_day < self.end_min {
            self.end_min - minute_of_day
        } else {
            (1440 - minute_of_day) + self.end_min
        };
        remaining_min as i64 * 60
    }

    /// Canonical representation.
    #[must_use]
    pub fn format(self) -> String {
        format!(
            "{:02}:{:02}-{:02}:{:02}",
            self.start_min / 60,
            self.start_min % 60,
            self.end_min / 60,
            self.end_min % 60
        )
    }
}

fn parse_hhmm(raw: &str) -> Result<u16, SettingsValueError> {
    let (hours, minutes) = raw
        .trim()
        .split_once(':')
        .ok_or(SettingsValueError("время должно быть в формате HH:MM"))?;
    if hours.is_empty()
        || minutes.is_empty()
        || !hours.chars().all(|ch| ch.is_ascii_digit())
        || !minutes.chars().all(|ch| ch.is_ascii_digit())
    {
        return Err(SettingsValueError("время должно быть в формате HH:MM"));
    }
    let hours = hours
        .parse::<u16>()
        .map_err(|_| SettingsValueError("время должно быть в формате HH:MM"))?;
    let minutes = minutes
        .parse::<u16>()
        .map_err(|_| SettingsValueError("время должно быть в формате HH:MM"))?;
    if hours > 23 || minutes > 59 {
        return Err(SettingsValueError("время вне диапазона"));
    }
    Ok(hours * 60 + minutes)
}

fn parse_range(
    raw: &str,
    min: i64,
    max: i64,
    rule: &'static str,
) -> Result<i64, SettingsValueError> {
    let value = raw
        .trim()
        .parse::<i64>()
        .map_err(|_| SettingsValueError(rule))?;
    if value < min || value > max {
        return Err(SettingsValueError(rule));
    }
    Ok(value)
}

/// Validate and normalize a user-supplied setting value.
pub fn normalize_setting(key: &str, raw: &str) -> Result<String, SettingsValueError> {
    match key {
        KEY_SUB_POLL_INTERVAL => parse_range(raw, 60, 3600, "интервал должен быть 60..3600 секунд")
            .map(|v| v.to_string()),
        KEY_TRACK_INTERVAL => parse_range(raw, 60, 3600, "интервал должен быть 60..3600 секунд")
            .map(|v| v.to_string()),
        KEY_TRACK_PAGES => {
            parse_range(raw, 1, 5, "страниц должно быть от 1 до 5").map(|v| v.to_string())
        }
        KEY_BUMP_POLL_INTERVAL => {
            parse_range(raw, 30, 3600, "интервал должен быть 30..3600 секунд")
                .map(|v| v.to_string())
        }
        KEY_QUIET_HOURS => {
            let parsed = QuietHours::parse(raw)?;
            Ok(parsed.map_or_else(|| "off".to_owned(), QuietHours::format))
        }
        KEY_PM_POLL_INTERVAL => parse_range(raw, 30, 3600, "интервал должен быть 30..3600 секунд")
            .map(|v| v.to_string()),
        KEY_PM_ALERTS => match raw.trim().to_ascii_lowercase().as_str() {
            "on" | "1" | "true" | "вкл" => Ok("on".to_owned()),
            "off" | "0" | "false" | "выкл" => Ok("off".to_owned()),
            _ => Err(SettingsValueError("pm_alerts: on или off")),
        },
        _ => Err(SettingsValueError("неизвестный параметр")),
    }
}

/// Parse a watch event argument with the default of both events.
pub fn parse_watch_events_or_all(raw: Option<&str>) -> Result<WatchEvents, SettingsValueError> {
    match raw {
        None => Ok(WatchEvents::ALL),
        Some(value) => WatchEvents::parse(value).map_err(|_| {
            SettingsValueError("события: all, replies, bumps или их комбинация через запятую")
        }),
    }
}
