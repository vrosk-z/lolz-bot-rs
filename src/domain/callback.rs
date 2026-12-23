//! Inline keyboard callback data encoding and parsing.

use std::fmt;

use super::i18n::Lang;
use super::settings::AlertMode;

/// Screen to open when an interactive dialogue is cancelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogueTarget {
    /// Auto-bump section hub.
    BumpAdd,
    /// Tracked forums hub.
    ForumAdd,
    /// Subscriptions hub.
    SubAdd,
    /// Settings screen.
    Settings,
}

impl DialogueTarget {
    const fn as_str(self) -> &'static str {
        match self {
            Self::BumpAdd => "badd",
            Self::ForumAdd => "fadd",
            Self::SubAdd => "sadd",
            Self::Settings => "settings",
        }
    }

    fn parse(raw: &str) -> Result<Self, CallbackError> {
        match raw {
            "badd" => Ok(Self::BumpAdd),
            "fadd" => Ok(Self::ForumAdd),
            "sadd" => Ok(Self::SubAdd),
            "settings" => Ok(Self::Settings),
            _ => Err(CallbackError),
        }
    }
}

/// Callback action carried in `callback_data`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Callback {
    /// Open the main menu.
    Menu,
    /// Show top bumpers for a forum.
    Top(i64),
    /// Show recent bumps for a forum.
    RecentBumps(i64),
    /// Show subscriptions.
    Subscriptions,
    /// Show the subscription picker.
    SubscriptionList,
    /// Open one subscription.
    SubscriptionDetail(i64),
    /// Ask for a thread reference to watch.
    SubscriptionAddStart,
    /// Explicitly set reply notifications for a subscription.
    SetSubscriptionReplies(i64, bool),
    /// Explicitly set bump notifications for a subscription.
    SetSubscriptionBumps(i64, bool),
    /// Explicitly subscribe to or unwatch a thread.
    SetWatch(i64, bool),
    /// Show tracked forums.
    Forums,
    /// Show the forum picker.
    ForumList,
    /// Open one tracked forum.
    ForumDetail(i64),
    /// Ask for a forum ID to track.
    ForumAddStart,
    /// Explicitly set a forum alert mode.
    SetForumAlert(i64, AlertMode),
    /// Explicitly set new-thread alerts for a tracked forum.
    SetForumNew(i64, bool),
    /// Remove a tracked forum.
    RemoveForum(i64),
    /// Show the commands reference.
    Help,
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
    /// Explicitly set the notification pause flag from the main menu.
    SetPaused(bool),
    /// Explicitly set the notification pause flag from settings.
    SetSettingsPaused(bool),
    /// Explicitly set interface language from settings.
    SetSettingsLang(Lang),
    /// Open the timezone selector.
    TimezonePicker,
    /// Set the display UTC offset in minutes.
    SetTimezone(i64),
    /// Prompt to edit quiet hours.
    EditQuietHours,
    /// Prompt to edit the subscription poll interval.
    EditSubInterval,
    /// Prompt to edit the tracker interval.
    EditTrackInterval,
    /// Prompt to edit tracked pages per forum.
    EditTrackPages,
    /// Prompt to edit the bumper check interval.
    EditBumpInterval,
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
    /// Explicitly enable or disable one auto-bump thread.
    SetBumpEnabled(i64, bool),
    /// Ask for a thread reference to add to auto-bump.
    BumpAddStart,
    /// Cancel the active interactive dialogue and open its return screen.
    CancelDialogue(DialogueTarget),
    /// Ask for confirmation before bumping a thread now.
    BumpConfirm(i64),
    /// Execute a manual bump.
    BumpNow(i64),
    /// Remove an auto-bump thread.
    RemoveBumpThread(i64),
}

fn bit(value: bool) -> &'static str {
    if value {
        "1"
    } else {
        "0"
    }
}

fn parse_bit(raw: &str) -> Result<bool, CallbackError> {
    match raw {
        "1" | "on" | "true" => Ok(true),
        "0" | "off" | "false" => Ok(false),
        _ => Err(CallbackError),
    }
}

fn split_id_rest(value: Option<&str>) -> Result<(i64, &str), CallbackError> {
    let (id_raw, rest) = value
        .ok_or(CallbackError)?
        .split_once(':')
        .ok_or(CallbackError)?;
    let id = id_raw.parse::<i64>().map_err(|_| CallbackError)?;
    if id > 0 {
        Ok((id, rest))
    } else {
        Err(CallbackError)
    }
}

impl Callback {
    /// Encode to compact `callback_data` (always below Telegram's 64-byte limit).
    #[must_use]
    pub fn encode(&self) -> String {
        match self {
            Self::Menu => "menu".to_owned(),
            Self::Top(forum_id) => format!("top:{forum_id}"),
            Self::RecentBumps(forum_id) => format!("bumps:{forum_id}"),
            Self::Subscriptions => "subs".to_owned(),
            Self::SubscriptionList => "slist".to_owned(),
            Self::SubscriptionDetail(thread_id) => format!("sub:{thread_id}"),
            Self::SubscriptionAddStart => "sadd".to_owned(),
            Self::SetSubscriptionReplies(thread_id, enabled) => {
                format!("srep:{thread_id}:{}", bit(*enabled))
            }
            Self::SetSubscriptionBumps(thread_id, enabled) => {
                format!("sbump:{thread_id}:{}", bit(*enabled))
            }
            Self::SetWatch(thread_id, watch) => format!("watch:{thread_id}:{}", bit(*watch)),
            Self::Forums => "forums".to_owned(),
            Self::ForumList => "flist".to_owned(),
            Self::ForumDetail(forum_id) => format!("forum:{forum_id}"),
            Self::ForumAddStart => "fadd".to_owned(),
            Self::SetForumAlert(forum_id, mode) => {
                format!("fal:{forum_id}:{}", mode.as_str())
            }
            Self::SetForumNew(forum_id, enabled) => {
                format!("fnew:{forum_id}:{}", bit(*enabled))
            }
            Self::RemoveForum(forum_id) => format!("fdel:{forum_id}"),
            Self::ConfirmRemoveForum(forum_id) => format!("fdel_ok:{forum_id}"),
            Self::Help => "help".to_owned(),
            Self::ConfirmRemoveBumpThread(thread_id) => format!("bdel_ok:{thread_id}"),
            Self::ConfirmRemoveSubscription(thread_id) => format!("unsub_ok:{thread_id}"),
            Self::Settings => "settings".to_owned(),
            Self::Status => "status".to_owned(),
            Self::SetPaused(paused) => format!("paused:{}", bit(*paused)),
            Self::SetSettingsPaused(paused) => format!("spaused:{}", bit(*paused)),
            Self::SetSettingsLang(lang) => format!("slang:{}", lang.as_str()),
            Self::TimezonePicker => "tzlist".to_owned(),
            Self::SetTimezone(offset_min) => format!("tz:{offset_min}"),
            Self::EditQuietHours => "eqh".to_owned(),
            Self::EditSubInterval => "esub".to_owned(),
            Self::EditTrackInterval => "etrack".to_owned(),
            Self::EditTrackPages => "epages".to_owned(),
            Self::EditBumpInterval => "ebump".to_owned(),
            Self::SetLang(lang) => format!("lang:{}", lang.as_str()),
            Self::OnboardingDone => "onboard:ok".to_owned(),
            Self::TokenHelp => "tokhelp".to_owned(),
            Self::BumpList => "bumps_my".to_owned(),
            Self::BumpThreads => "bthreads".to_owned(),
            Self::BumpThread(thread_id) => format!("bthread:{thread_id}"),
            Self::SetBumpEnabled(thread_id, enabled) => {
                format!("benable:{thread_id}:{}", bit(*enabled))
            }
            Self::BumpAddStart => "badd".to_owned(),
            Self::CancelDialogue(target) => format!("dlgcancel:{}", target.as_str()),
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
            "top" => Self::Top(parse_id(arg)?),
            "bumps" => Self::RecentBumps(parse_id(arg)?),
            "subs" if arg.is_none() => Self::Subscriptions,
            "slist" if arg.is_none() => Self::SubscriptionList,
            "sub" => Self::SubscriptionDetail(parse_id(arg)?),
            "sadd" if arg.is_none() => Self::SubscriptionAddStart,
            "srep" => {
                let (id, rest) = split_id_rest(arg)?;
                Self::SetSubscriptionReplies(id, parse_bit(rest)?)
            }
            "sbump" => {
                let (id, rest) = split_id_rest(arg)?;
                Self::SetSubscriptionBumps(id, parse_bit(rest)?)
            }
            "watch" => {
                let (id, rest) = split_id_rest(arg)?;
                Self::SetWatch(id, parse_bit(rest)?)
            }
            "forums" if arg.is_none() => Self::Forums,
            "flist" if arg.is_none() => Self::ForumList,
            "forum" => Self::ForumDetail(parse_id(arg)?),
            "fadd" if arg.is_none() => Self::ForumAddStart,
            "help" if arg.is_none() => Self::Help,
            "fal" => {
                let (id, rest) = split_id_rest(arg)?;
                Self::SetForumAlert(id, AlertMode::parse(rest).map_err(|_| CallbackError)?)
            }
            "fnew" => {
                let (id, rest) = split_id_rest(arg)?;
                Self::SetForumNew(id, parse_bit(rest)?)
            }
            "fdel" => Self::RemoveForum(parse_id(arg)?),
            "fdel_ok" => Self::ConfirmRemoveForum(parse_id(arg)?),
            "bdel_ok" => Self::ConfirmRemoveBumpThread(parse_id(arg)?),
            "unsub_ok" => Self::ConfirmRemoveSubscription(parse_id(arg)?),
            "settings" if arg.is_none() => Self::Settings,
            "status" if arg.is_none() => Self::Status,
            "paused" => Self::SetPaused(parse_bit(arg.ok_or(CallbackError)?)?),
            "spaused" => Self::SetSettingsPaused(parse_bit(arg.ok_or(CallbackError)?)?),
            "slang" => Self::SetSettingsLang(
                Lang::parse(arg.ok_or(CallbackError)?).map_err(|_| CallbackError)?,
            ),
            "tzlist" if arg.is_none() => Self::TimezonePicker,
            "tz" => {
                let offset = arg
                    .ok_or(CallbackError)?
                    .parse::<i64>()
                    .map_err(|_| CallbackError)?;
                if !(-720..=840).contains(&offset) {
                    return Err(CallbackError);
                }
                Self::SetTimezone(offset)
            }
            "eqh" if arg.is_none() => Self::EditQuietHours,
            "esub" if arg.is_none() => Self::EditSubInterval,
            "etrack" if arg.is_none() => Self::EditTrackInterval,
            "epages" if arg.is_none() => Self::EditTrackPages,
            "ebump" if arg.is_none() => Self::EditBumpInterval,
            "lang" => {
                Self::SetLang(Lang::parse(arg.unwrap_or_default()).map_err(|_| CallbackError)?)
            }
            "onboard" if arg == Some("ok") => Self::OnboardingDone,
            "tokhelp" if arg.is_none() => Self::TokenHelp,
            "bumps_my" if arg.is_none() => Self::BumpList,
            "bthreads" if arg.is_none() => Self::BumpThreads,
            "bthread" => Self::BumpThread(parse_id(arg)?),
            "benable" => {
                let (id, rest) = split_id_rest(arg)?;
                Self::SetBumpEnabled(id, parse_bit(rest)?)
            }
            "badd" if arg.is_none() => Self::BumpAddStart,
            "dlgcancel" => Self::CancelDialogue(DialogueTarget::parse(arg.ok_or(CallbackError)?)?),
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
