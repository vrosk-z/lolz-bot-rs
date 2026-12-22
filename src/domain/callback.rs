//! Inline keyboard callback data encoding and parsing.

use std::fmt;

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
    /// Show settings.
    Settings,
    /// Show service status.
    Status,
    /// Pause or resume notifications.
    TogglePause,
    /// Show bump threads.
    BumpList,
    /// Ask for confirmation before bumping a thread now.
    BumpConfirm(i64),
    /// Execute a manual bump.
    BumpNow(i64),
    /// Remove an auto-bump thread.
    RemoveBumpThread(i64),
    /// Show forum private conversations.
    Conversations,
    /// Show messages of a conversation.
    OpenConversation(i64),
    /// Mark a conversation as read on the forum.
    MarkConversationRead(i64),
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
            Self::Settings => "settings".to_owned(),
            Self::Status => "status".to_owned(),
            Self::TogglePause => "pause".to_owned(),
            Self::BumpList => "bumps_my".to_owned(),
            Self::BumpConfirm(thread_id) => format!("bnow:{thread_id}"),
            Self::BumpNow(thread_id) => format!("byes:{thread_id}"),
            Self::RemoveBumpThread(thread_id) => format!("bdel:{thread_id}"),
            Self::Conversations => "pm".to_owned(),
            Self::OpenConversation(conversation_id) => format!("pmshow:{conversation_id}"),
            Self::MarkConversationRead(conversation_id) => format!("pmread:{conversation_id}"),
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
            "settings" if arg.is_none() => Self::Settings,
            "status" if arg.is_none() => Self::Status,
            "pause" if arg.is_none() => Self::TogglePause,
            "bumps_my" if arg.is_none() => Self::BumpList,
            "bnow" => Self::BumpConfirm(parse_id(arg)?),
            "byes" => Self::BumpNow(parse_id(arg)?),
            "bdel" => Self::RemoveBumpThread(parse_id(arg)?),
            "pm" if arg.is_none() => Self::Conversations,
            "pmshow" => Self::OpenConversation(parse_id(arg)?),
            "pmread" => Self::MarkConversationRead(parse_id(arg)?),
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
