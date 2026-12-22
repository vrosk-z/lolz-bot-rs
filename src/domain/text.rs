//! Pure text helpers shared by parsers and views.

/// Escape text for Telegram HTML parse mode.
#[must_use]
pub fn html_escape(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

/// Escape text for Telegram HTML parse mode without exceeding `max_utf16` code units.
///
/// Escaping is performed per character before counting so entities such as `&lt;`
/// never push a message past Telegram's 4096 UTF-16 unit limit.
#[must_use]
pub fn html_escape_limited(raw: &str, max_utf16: usize) -> String {
    if max_utf16 == 0 {
        return String::new();
    }
    let full = html_escape(raw);
    if full.encode_utf16().count() <= max_utf16 {
        return full;
    }
    let budget = max_utf16.saturating_sub(1);
    let mut out = String::with_capacity(budget.min(full.len()));
    let mut used = 0usize;
    for ch in raw.chars() {
        let mut buf = [0u8; 4];
        let piece = match ch {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            other => other.encode_utf8(&mut buf),
        };
        let piece_units = piece.encode_utf16().count();
        if used.saturating_add(piece_units) > budget {
            break;
        }
        out.push_str(piece);
        used = used.saturating_add(piece_units);
    }
    out.push('…');
    out
}

/// Escape a value placed inside a double-quoted HTML attribute.
#[must_use]
pub fn html_attr_escape(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

/// Truncate by character count, appending an ellipsis when shortened.
#[must_use]
pub fn truncate_chars(raw: &str, max_chars: usize) -> String {
    if raw.chars().count() <= max_chars {
        return raw.to_owned();
    }
    if max_chars == 0 {
        return String::new();
    }
    let mut truncated: String = raw.chars().take(max_chars.saturating_sub(1)).collect();
    truncated.push('…');
    truncated
}

/// Collapse whitespace and drop `[IMG]` placeholders for compact previews.
#[must_use]
pub fn snippet(raw: &str, max_chars: usize) -> String {
    let cleaned: Vec<&str> = raw
        .split_whitespace()
        .filter(|token| !token.eq_ignore_ascii_case("[IMG]"))
        .collect();
    let joined = cleaned.join(" ");
    truncate_chars(&joined, max_chars)
}

/// Clean post text while preserving line breaks and dropping `[IMG]` placeholders.
#[must_use]
pub fn clean_multiline(raw: &str, max_chars: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut blank_seen = false;
    for line in raw.lines() {
        let cleaned: Vec<&str> = line
            .split_whitespace()
            .filter(|token| !token.eq_ignore_ascii_case("[IMG]"))
            .collect();
        if cleaned.is_empty() {
            if !lines.is_empty() && !blank_seen {
                lines.push(String::new());
                blank_seen = true;
            }
        } else {
            lines.push(cleaned.join(" "));
            blank_seen = false;
        }
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    truncate_chars(&lines.join("\n"), max_chars)
}

/// Format a duration in seconds as compact localized text (`18ч 05м` or `18h 05m`).
#[must_use]
pub fn format_duration(seconds: Option<i64>, lang: super::i18n::Lang) -> String {
    let Some(total) = seconds.filter(|value| *value > 0) else {
        return "-".to_owned();
    };
    let mins = total / 60;
    let hours = mins / 60;
    let rem_mins = mins % 60;
    let days = hours / 24;
    let rem_hours = hours % 24;
    let d = lang.pick("д", "d");
    let h = lang.pick("ч", "h");
    let m = lang.pick("м", "m");
    if days > 0 {
        format!("{days}{d} {rem_hours}{h}")
    } else if hours > 0 {
        format!("{hours}{h} {rem_mins:02}{m}")
    } else {
        format!("{rem_mins}{m}")
    }
}

/// Estimate a bump tier label from an observed interval in seconds.
#[must_use]
pub fn guess_cooldown_label(interval_sec: Option<i64>, lang: super::i18n::Lang) -> String {
    let Some(interval) = interval_sec.filter(|value| *value > 0) else {
        return "?".to_owned();
    };
    let h = lang.pick("ч", "h");
    let hours = interval as f64 / 3600.0;
    if hours <= 13.5 {
        format!("~12{h}")
    } else if hours <= 20.0 {
        format!("~18{h}")
    } else if hours <= 38.0 {
        format!("~36{h}")
    } else if hours <= 52.0 {
        format!("~48{h}")
    } else {
        format!("~{}{h}", hours.round() as i64)
    }
}
