//! Interface language selection for Telegram messages and commands.

use super::settings::SettingsValueError;

/// Supported bot interface languages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    /// Russian (default).
    #[default]
    Ru,
    /// English.
    En,
}

impl Lang {
    /// Parse a stored or user-supplied language code.
    pub fn parse(raw: &str) -> Result<Self, SettingsValueError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ru" | "rus" | "russian" => Ok(Self::Ru),
            "en" | "eng" | "english" => Ok(Self::En),
            _ => Err(SettingsValueError::new(
                "язык должен быть ru или en",
                "language must be ru or en",
            )),
        }
    }

    /// Canonical code stored in SQLite.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ru => "ru",
            Self::En => "en",
        }
    }

    /// Switch to the other language.
    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Ru => Self::En,
            Self::En => Self::Ru,
        }
    }

    /// Pick a localized static string.
    #[must_use]
    pub const fn pick<'a>(self, ru: &'a str, en: &'a str) -> &'a str {
        match self {
            Self::Ru => ru,
            Self::En => en,
        }
    }
}
