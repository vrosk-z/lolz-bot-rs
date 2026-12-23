//! Inline keyboard construction helpers with Bot API button styles.

use frankenstein::types::{
    ButtonStyle, DisabledButton, InlineKeyboardButton, InlineKeyboardMarkup,
};

fn button(
    text: String,
    url: Option<String>,
    callback_data: Option<String>,
    style: Option<ButtonStyle>,
) -> InlineKeyboardButton {
    InlineKeyboardButton {
        text,
        icon_custom_emoji_id: None,
        url,
        login_url: None,
        callback_data,
        web_app: None,
        switch_inline_query: None,
        switch_inline_query_current_chat: None,
        switch_inline_query_chosen_chat: None,
        copy_text: None,
        callback_game: None,
        pay: None,
        style,
        disabled: None,
    }
}

/// Button that opens a URL with primary styling.
#[must_use]
pub fn url_button(text: impl Into<String>, url: impl Into<String>) -> InlineKeyboardButton {
    button(
        text.into(),
        Some(url.into()),
        None,
        Some(ButtonStyle::Primary),
    )
}

/// Neutral callback button.
#[must_use]
pub fn callback_button(text: impl Into<String>, data: impl Into<String>) -> InlineKeyboardButton {
    button(text.into(), None, Some(data.into()), None)
}

/// Primary (blue) callback button for main actions.
#[must_use]
pub fn primary_callback_button(
    text: impl Into<String>,
    data: impl Into<String>,
) -> InlineKeyboardButton {
    button(
        text.into(),
        None,
        Some(data.into()),
        Some(ButtonStyle::Primary),
    )
}

/// Success (green) callback button for confirmations and enabling actions.
#[must_use]
pub fn success_callback_button(
    text: impl Into<String>,
    data: impl Into<String>,
) -> InlineKeyboardButton {
    button(
        text.into(),
        None,
        Some(data.into()),
        Some(ButtonStyle::Success),
    )
}

/// Danger (red) callback button for destructive or unsubscribe actions.
#[must_use]
pub fn danger_callback_button(
    text: impl Into<String>,
    data: impl Into<String>,
) -> InlineKeyboardButton {
    button(
        text.into(),
        None,
        Some(data.into()),
        Some(ButtonStyle::Danger),
    )
}

/// Disabled callback button for unavailable actions.
#[must_use]
pub fn disabled_callback_button(
    text: impl Into<String>,
    data: impl Into<String>,
) -> InlineKeyboardButton {
    let mut button = callback_button(text, data);
    button.disabled = Some(DisabledButton {});
    button
}

/// Inline keyboard from rows of buttons.
#[must_use]
pub fn keyboard(rows: Vec<Vec<InlineKeyboardButton>>) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup {
        inline_keyboard: rows,
        force_reply: None,
    }
}
