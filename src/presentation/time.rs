//! Timestamp and UTC offset formatting helpers.

use time::macros::format_description;
use time::{OffsetDateTime, UtcOffset};

fn utc_offset(offset_min: i64) -> UtcOffset {
    let seconds = i32::try_from(offset_min.clamp(-720, 840)).unwrap_or(0) * 60;
    UtcOffset::from_whole_seconds(seconds).unwrap_or(UtcOffset::UTC)
}

fn to_local(ts: i64, offset_min: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp(ts)
        .ok()
        .map(|value| value.to_offset(utc_offset(offset_min)))
}

/// Format `dd.mm HH:MM` in the configured UTC offset, or a hyphen for missing timestamps.
#[must_use]
pub fn fmt_datetime(ts: Option<i64>, offset_min: i64) -> String {
    let Some(value) = ts
        .filter(|value| *value > 0)
        .and_then(|value| to_local(value, offset_min))
    else {
        return "-".to_owned();
    };
    value
        .format(format_description!("[day].[month] [hour]:[minute]"))
        .unwrap_or_else(|_| "-".to_owned())
}

/// Format a timestamp as a Rich Message `<tg-time>` element with a static fallback.
#[must_use]
pub fn fmt_datetime_tag(ts: Option<i64>, offset_min: i64) -> String {
    match ts.filter(|value| *value > 0) {
        Some(ts) => format!(
            "<tg-time unix=\"{ts}\" format=\"wDT\">{}</tg-time>",
            fmt_datetime(Some(ts), offset_min)
        ),
        None => "-".to_owned(),
    }
}

/// Minute of day in the configured UTC offset.
#[must_use]
pub fn minute_of_day(ts: i64, offset_min: i64) -> u16 {
    let Some(value) = to_local(ts, offset_min) else {
        return 0;
    };
    u16::from(value.hour()) * 60 + u16::from(value.minute())
}

/// Format a UTC offset as `UTC+03:00` or `UTC-05:30`.
#[must_use]
pub fn format_utc_offset(offset_min: i64) -> String {
    let sign = if offset_min < 0 { '-' } else { '+' };
    let abs = offset_min.abs();
    format!("UTC{sign}{:02}:{:02}", abs / 60, abs % 60)
}
