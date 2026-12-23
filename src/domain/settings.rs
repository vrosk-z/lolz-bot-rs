//! Runtime settings stored in the database and editable from Telegram.

use super::i18n::Lang;
use super::subscription::WatchEvents;

/// Setting keys editable through `/settings set`.
pub const KEY_SUB_POLL_INTERVAL: &str = "sub_poll_interval_sec";
/// Setting key for the listing tracker interval.
pub const KEY_TRACK_INTERVAL: &str = "track_interval_sec";
/// Setting key for the number of listing pages tracked per forum.
pub const KEY_TRACK_PAGES: &str = "track_pages";
/// Setting key for how often the bumper re-checks unknown cooldown states.
pub const KEY_BUMP_POLL_INTERVAL: &str = "bump_poll_interval_sec";
/// Setting key for quiet hours (`off` or `HH:MM-HH:MM`) in the configured UTC offset.
pub const KEY_QUIET_HOURS: &str = "quiet_hours";
/// Setting key for the display UTC offset in minutes (`-720..=840`).
pub const KEY_UTC_OFFSET: &str = "utc_offset_min";
/// Setting key for the global notification pause flag (`0`/`1`).
pub const KEY_PAUSED: &str = "paused";
/// Setting key for the interface language (`ru`/`en`).
pub const KEY_LANG: &str = "lang";

/// Default subscription polling interval in seconds.
pub const DEFAULT_SUB_POLL_INTERVAL: i64 = 180;
/// Default listing tracker interval in seconds.
pub const DEFAULT_TRACK_INTERVAL: i64 = 300;
/// Default listing pages per forum.
pub const DEFAULT_TRACK_PAGES: i64 = 3;
/// Default bumper re-check interval in seconds.
pub const DEFAULT_BUMP_POLL_INTERVAL: i64 = 60;
/// Default UTC offset in minutes (UTC+03:00).
pub const DEFAULT_UTC_OFFSET_MIN: i64 = 180;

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
            _ => Err(SettingsValueError::new(
                "режим алертов: off, above или all",
                "alert mode must be off, above, or all",
            )),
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

    /// Localized label for views.
    #[must_use]
    pub const fn label(self, lang: Lang) -> &'static str {
        match self {
            Self::Off => lang.pick("выкл", "off"),
            Self::Above => lang.pick("выше меня / топ-10", "above me / top-10"),
            Self::All => lang.pick("все", "all"),
        }
    }
}

/// Invalid setting value with Russian and English messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{en}")]
pub struct SettingsValueError {
    ru: &'static str,
    en: &'static str,
}

impl SettingsValueError {
    /// Build a localized validation error.
    #[must_use]
    pub const fn new(ru: &'static str, en: &'static str) -> Self {
        Self { ru, en }
    }

    /// Pick the message in the active interface language.
    #[must_use]
    pub const fn message(self, lang: Lang) -> &'static str {
        lang.pick(self.ru, self.en)
    }
}

/// Quiet hours window in the configured UTC offset. Windows crossing midnight are supported.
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
        let (start, end) = trimmed.split_once('-').ok_or(SettingsValueError::new(
            "тихие часы: off или HH:MM-HH:MM",
            "quiet hours must be off or HH:MM-HH:MM",
        ))?;
        let start_min = parse_hhmm(start)?;
        let end_min = parse_hhmm(end)?;
        if start_min == end_min {
            return Err(SettingsValueError::new(
                "начало и конец тихих часов должны отличаться",
                "quiet hours start and end must differ",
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
    let (hours, minutes) = raw.trim().split_once(':').ok_or(SettingsValueError::new(
        "время должно быть в формате HH:MM",
        "time must use HH:MM format",
    ))?;
    if hours.is_empty()
        || minutes.is_empty()
        || !hours.chars().all(|ch| ch.is_ascii_digit())
        || !minutes.chars().all(|ch| ch.is_ascii_digit())
    {
        return Err(SettingsValueError::new(
            "время должно быть в формате HH:MM",
            "time must use HH:MM format",
        ));
    }
    let hours = hours.parse::<u16>().map_err(|_| {
        SettingsValueError::new(
            "время должно быть в формате HH:MM",
            "time must use HH:MM format",
        )
    })?;
    let minutes = minutes.parse::<u16>().map_err(|_| {
        SettingsValueError::new(
            "время должно быть в формате HH:MM",
            "time must use HH:MM format",
        )
    })?;
    if hours > 23 || minutes > 59 {
        return Err(SettingsValueError::new(
            "время вне диапазона",
            "time is out of range",
        ));
    }
    Ok(hours * 60 + minutes)
}

fn parse_range(
    raw: &str,
    min: i64,
    max: i64,
    ru: &'static str,
    en: &'static str,
) -> Result<i64, SettingsValueError> {
    let value = raw
        .trim()
        .parse::<i64>()
        .map_err(|_| SettingsValueError::new(ru, en))?;
    if value < min || value > max {
        return Err(SettingsValueError::new(ru, en));
    }
    Ok(value)
}

/// Parse a UTC offset in minutes (`180`, `+03:00`, `UTC+03:00`, `-05:30`).
pub fn parse_utc_offset(raw: &str) -> Result<i64, SettingsValueError> {
    let trimmed = raw.trim();
    if let Ok(minutes) = trimmed.parse::<i64>() {
        return validate_utc_offset(minutes);
    }
    let value = trimmed
        .strip_prefix("UTC")
        .or_else(|| trimmed.strip_prefix("utc"))
        .unwrap_or(trimmed);
    let (sign, rest) = if let Some(rest) = value.strip_prefix('+') {
        (1_i64, rest)
    } else if let Some(rest) = value.strip_prefix('-') {
        (-1_i64, rest)
    } else {
        return Err(SettingsValueError::new(
            "часовой пояс: UTC+HH:MM или минуты",
            "UTC offset must be UTC+HH:MM or minutes",
        ));
    };
    let (hours_raw, minutes_raw) = rest.split_once(':').unwrap_or((rest, "0"));
    if hours_raw.is_empty() || minutes_raw.is_empty() {
        return Err(SettingsValueError::new(
            "часовой пояс: UTC+HH:MM или минуты",
            "UTC offset must be UTC+HH:MM or minutes",
        ));
    }
    let hours = hours_raw.parse::<i64>().map_err(|_| {
        SettingsValueError::new(
            "часовой пояс: UTC+HH:MM или минуты",
            "UTC offset must be UTC+HH:MM or minutes",
        )
    })?;
    let minutes = minutes_raw.parse::<i64>().map_err(|_| {
        SettingsValueError::new(
            "часовой пояс: UTC+HH:MM или минуты",
            "UTC offset must be UTC+HH:MM or minutes",
        )
    })?;
    if !(0..=14).contains(&hours) || !(0..=59).contains(&minutes) {
        return Err(SettingsValueError::new(
            "часовой пояс вне диапазона",
            "UTC offset is out of range",
        ));
    }
    validate_utc_offset(sign * (hours * 60 + minutes))
}

fn validate_utc_offset(minutes: i64) -> Result<i64, SettingsValueError> {
    if (-720..=840).contains(&minutes) {
        Ok(minutes)
    } else {
        Err(SettingsValueError::new(
            "часовой пояс вне диапазона",
            "UTC offset is out of range",
        ))
    }
}

/// Validate and normalize a user-supplied setting value.
pub fn normalize_setting(key: &str, raw: &str) -> Result<String, SettingsValueError> {
    match key {
        KEY_SUB_POLL_INTERVAL | KEY_TRACK_INTERVAL => parse_range(
            raw,
            60,
            3600,
            "интервал должен быть 60..3600 секунд",
            "interval must be 60..3600 seconds",
        )
        .map(|v| v.to_string()),
        KEY_TRACK_PAGES => parse_range(
            raw,
            1,
            5,
            "страниц должно быть от 1 до 5",
            "pages must be from 1 to 5",
        )
        .map(|v| v.to_string()),
        KEY_BUMP_POLL_INTERVAL => parse_range(
            raw,
            30,
            3600,
            "интервал должен быть 30..3600 секунд",
            "interval must be 30..3600 seconds",
        )
        .map(|v| v.to_string()),
        KEY_QUIET_HOURS => {
            let parsed = QuietHours::parse(raw)?;
            Ok(parsed.map_or_else(|| "off".to_owned(), QuietHours::format))
        }
        KEY_UTC_OFFSET => parse_utc_offset(raw).map(|value| value.to_string()),
        KEY_LANG => Lang::parse(raw).map(|lang| lang.as_str().to_owned()),
        _ => Err(SettingsValueError::new(
            "неизвестный параметр",
            "unknown setting",
        )),
    }
}

/// Parse a watch event argument with the default of both events.
pub fn parse_watch_events_or_all(raw: Option<&str>) -> Result<WatchEvents, SettingsValueError> {
    match raw {
        None => Ok(WatchEvents::ALL),
        Some(value) => WatchEvents::parse(value).map_err(|_| {
            SettingsValueError::new(
                "события: all, replies, bumps или их комбинация через запятую",
                "events must be all, replies, bumps, or a comma-separated combination",
            )
        }),
    }
}
