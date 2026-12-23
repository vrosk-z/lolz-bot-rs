//! Inline keyboard callback data encoding and parsing.

use std::fmt;

use super::i18n::Lang;

/// Callback action carried in `callback_data`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Callback {
    /// Open the main menu.
    Menu,
    /// Show positions and bump status for owned threads.
    Positions,
    /// Show top bumpers for a forum.
    Top(i64),
    /// Show recent bumps for a forum.
    RecentBumps(i64),
    /// Show subscriptions.
    Subscriptions,
    /// Toggle a thread subscription.
    ToggleWatch(i64),
    /// Show tracked forums.
    Forums,
    /// Cycle a forum alert mode.
    CycleForumAlert(i64),
    /// Toggle new-thread alerts for a tracked forum.
    ToggleForumNew(i64),
    /// Remove a tracked forum.
    RemoveForum(i64),
    /// Confirm removing a tracked forum.
    ConfirmRemoveForum(i64),
    /// Confirm removing an auto-bump thread.
    ConfirmRemoveBumpThread(i64),
    /// Confirm unwatching a subscribed thread.
    ConfirmRemoveSubscription(i64),
    /// Show settings.
    Settings,
    /// Show service status.
    Status,
    /// Pause or resume notifications.
    TogglePause,
    /// Switch interface language between Russian and English.
    ToggleLang,
    /// Explicitly select interface language during onboarding.
    SetLang(Lang),
    /// Dismiss the token memo and open the main menu.
    OnboardingDone,
    /// Show instructions for updating the Lolzteam API token in `.env`.
    TokenHelp,
    /// Show the auto-bump hub.
    BumpList,
    /// Show the auto-bump thread picker.
    BumpThreads,
    /// Open one auto-bump thread.
    BumpThread(i64),
    /// Enable or disable one auto-bump thread.
    ToggleBumpEnabled(i64),
    /// Ask for a thread reference to add to auto-bump.
    BumpAddStart,
    /// Cancel the active interactive dialogue.
    CancelDialogue,
    /// Ask for confirmation before bumping a thread now.
    BumpConfirm(i64),
    /// Execute a manual bump.
    BumpNow(i64),
    /// Remove an auto-bump thread.
    RemoveBumpThread(i64),
}

impl Callback {
    /// Encode to compact `callback_data` (always below Telegram's 64-byte limit).
    #[must_use]
    pub fn encode(&self) -> String {
        match self {
            Self::Menu => "menu".to_owned(),
            Self::Positions => "pos".to_owned(),
            Self::Top(forum_id) => format!("top:{forum_id}"),
            Self::RecentBumps(forum_id) => format!("bumps:{forum_id}"),
            Self::Subscriptions => "subs".to_owned(),
            Self::ToggleWatch(thread_id) => format!("watch:{thread_id}"),
            Self::Forums => "forums".to_owned(),
            Self::CycleForumAlert(forum_id) => format!("fal:{forum_id}"),
            Self::ToggleForumNew(forum_id) => format!("fnew:{forum_id}"),
            Self::RemoveForum(forum_id) => format!("fdel:{forum_id}"),
            Self::ConfirmRemoveForum(forum_id) => format!("fdel_ok:{forum_id}"),
            Self::ConfirmRemoveBumpThread(thread_id) => format!("bdel_ok:{thread_id}"),
            Self::ConfirmRemoveSubscription(thread_id) => format!("unsub_ok:{thread_id}"),
            Self::Settings => "settings".to_owned(),
            Self::Status => "status".to_owned(),
            Self::TogglePause => "pause".to_owned(),
            Self::ToggleLang => "lang".to_owned(),
            Self::SetLang(lang) => format!("lang:{}", lang.as_str()),
            Self::OnboardingDone => "onboard:ok".to_owned(),
            Self::TokenHelp => "tokhelp".to_owned(),
            Self::BumpList => "bumps_my".to_owned(),
            Self::BumpThreads => "bthreads".to_owned(),
            Self::BumpThread(thread_id) => format!("bthread:{thread_id}"),
            Self::ToggleBumpEnabled(thread_id) => format!("benable:{thread_id}"),
            Self::BumpAddStart => "badd".to_owned(),
            Self::CancelDialogue => "dlgcancel".to_owned(),
            Self::BumpConfirm(thread_id) => format!("bnow:{thread_id}"),
            Self::BumpNow(thread_id) => format!("byes:{thread_id}"),
            Self::RemoveBumpThread(thread_id) => format!("bdel:{thread_id}"),
        }
    }

    /// Parse `callback_data` produced by [`Callback::encode`].
    pub fn parse(raw: &str) -> Result<Self, CallbackError> {
        let (prefix, arg) = match raw.split_once(':') {
            Some((prefix, arg)) => (prefix, Some(arg)),
            None => (raw, None),
        };
        let parse_id = |value: Option<&str>| -> Result<i64, CallbackError> {
            let raw_id = value.ok_or(CallbackError)?;
            let id = raw_id.parse::<i64>().map_err(|_| CallbackError)?;
            if id > 0 {
                Ok(id)
            } else {
                Err(CallbackError)
            }
        };
        let callback = match prefix {
            "menu" if arg.is_none() => Self::Menu,
            "pos" if arg.is_none() => Self::Positions,
            "top" => Self::Top(parse_id(arg)?),
            "bumps" => Self::RecentBumps(parse_id(arg)?),
            "subs" if arg.is_none() => Self::Subscriptions,
            "watch" => Self::ToggleWatch(parse_id(arg)?),
            "forums" if arg.is_none() => Self::Forums,
            "fal" => Self::CycleForumAlert(parse_id(arg)?),
            "fnew" => Self::ToggleForumNew(parse_id(arg)?),
            "fdel" => Self::RemoveForum(parse_id(arg)?),
            "fdel_ok" => Self::ConfirmRemoveForum(parse_id(arg)?),
            "bdel_ok" => Self::ConfirmRemoveBumpThread(parse_id(arg)?),
            "unsub_ok" => Self::ConfirmRemoveSubscription(parse_id(arg)?),
            "settings" if arg.is_none() => Self::Settings,
            "status" if arg.is_none() => Self::Status,
            "pause" if arg.is_none() => Self::TogglePause,
            "lang" if arg.is_none() => Self::ToggleLang,
            "lang" => {
                Self::SetLang(Lang::parse(arg.unwrap_or_default()).map_err(|_| CallbackError)?)
            }
            "onboard" if arg == Some("ok") => Self::OnboardingDone,
            "tokhelp" if arg.is_none() => Self::TokenHelp,
            "bumps_my" if arg.is_none() => Self::BumpList,
            "bthreads" if arg.is_none() => Self::BumpThreads,
            "bthread" => Self::BumpThread(parse_id(arg)?),
            "benable" => Self::ToggleBumpEnabled(parse_id(arg)?),
            "badd" if arg.is_none() => Self::BumpAddStart,
            "dlgcancel" if arg.is_none() => Self::CancelDialogue,
            "bnow" => Self::BumpConfirm(parse_id(arg)?),
            "byes" => Self::BumpNow(parse_id(arg)?),
            "bdel" => Self::RemoveBumpThread(parse_id(arg)?),
            _ => return Err(CallbackError),
        };
        Ok(callback)
    }
}

impl fmt::Display for Callback {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.encode())
    }
}

/// Unrecognized or malformed callback data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("unknown callback data")]
pub struct CallbackError;
