//! Inline keyboard construction helpers.

use frankenstein::types::{InlineKeyboardButton, InlineKeyboardMarkup};

fn button(
    text: String,
    url: Option<String>,
    callback_data: Option<String>,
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
        style: None,
        disabled: None,
    }
}

/// Button that opens a URL.
#[must_use]
pub fn url_button(text: impl Into<String>, url: impl Into<String>) -> InlineKeyboardButton {
    button(text.into(), Some(url.into()), None)
}

/// Button that sends callback data to the bot.
#[must_use]
pub fn callback_button(text: impl Into<String>, data: impl Into<String>) -> InlineKeyboardButton {
    button(text.into(), None, Some(data.into()))
}

/// Inline keyboard from rows of buttons.
#[must_use]
pub fn keyboard(rows: Vec<Vec<InlineKeyboardButton>>) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup {
        inline_keyboard: rows,
        force_reply: None,
    }
}
