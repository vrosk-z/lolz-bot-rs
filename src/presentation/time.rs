//! Moscow time formatting helpers (UTC+3, no DST).

use time::macros::format_description;
use time::{OffsetDateTime, UtcOffset};

fn msk_offset() -> UtcOffset {
    UtcOffset::from_hms(3, 0, 0).unwrap_or(UtcOffset::UTC)
}

fn to_msk(ts: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp(ts)
        .ok()
        .map(|value| value.to_offset(msk_offset()))
}

/// Format `dd.mm HH:MM MSK`, or an em dash for missing timestamps.
#[must_use]
pub fn fmt_datetime_msk(ts: Option<i64>) -> String {
    let Some(value) = ts.filter(|value| *value > 0).and_then(to_msk) else {
        return "—".to_owned();
    };
    value
        .format(format_description!("[day].[month] [hour]:[minute] MSK"))
        .unwrap_or_else(|_| "—".to_owned())
}

/// Format `dd.mm HH:MM`, or an em dash for missing timestamps.
#[must_use]
pub fn fmt_short_msk(ts: Option<i64>) -> String {
    let Some(value) = ts.filter(|value| *value > 0).and_then(to_msk) else {
        return "—".to_owned();
    };
    value
        .format(format_description!("[day].[month] [hour]:[minute]"))
        .unwrap_or_else(|_| "—".to_owned())
}

/// Format `HH:MM MSK`, or an em dash for missing timestamps.
#[must_use]
pub fn fmt_hm_msk(ts: Option<i64>) -> String {
    let Some(value) = ts.filter(|value| *value > 0).and_then(to_msk) else {
        return "—".to_owned();
    };
    value
        .format(format_description!("[hour]:[minute] MSK"))
        .unwrap_or_else(|_| "—".to_owned())
}

/// Minute of day in MSK for a timestamp.
#[must_use]
pub fn msk_minute_of_day(ts: i64) -> u16 {
    let Some(value) = to_msk(ts) else {
        return 0;
    };
    u16::from(value.hour()) * 60 + u16::from(value.minute())
}
