//! Pure bump scheduling rules.

/// Whether a thread can be bumped now according to the API bump state.
#[must_use]
pub const fn is_bump_due(can: bool, next_available_time: Option<i64>, now: i64) -> bool {
    if !can {
        return false;
    }
    match next_available_time {
        Some(available_at) => available_at <= now,
        None => true,
    }
}

/// Backoff timestamp after a failed bump request.
#[must_use]
pub fn bump_error_backoff(now: i64, attempts: u32, retry_after_sec: Option<i64>) -> i64 {
    if let Some(seconds) = retry_after_sec {
        return now.saturating_add(seconds.clamp(1, 3600));
    }
    let exponent = attempts.min(6);
    let delay = 30_i64.saturating_mul(1_i64 << exponent);
    now.saturating_add(delay.min(1800))
}
