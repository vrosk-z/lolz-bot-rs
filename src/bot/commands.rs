//! Slash command parsing independent of Telegram update types.

/// Forum management subcommand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForumAction {
    /// List tracked forums.
    List,
    /// Add a forum by numeric id.
    Add(String),
    /// Remove a forum by numeric id.
    Remove(String),
    /// Set the competitor bump alert mode.
    Alert {
        /// Raw forum id argument.
        forum_id: String,
        /// Raw alert mode argument.
        mode: String,
    },
    /// Toggle new-thread alerts for a tracked forum.
    New {
        /// Raw forum id argument.
        forum_id: String,
        /// Raw toggle argument (`on`/`off`).
        enabled: String,
    },
}

/// Auto-bump management subcommand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BumpAction {
    /// List auto-bump threads.
    List,
    /// Add a thread by id or URL.
    Add(String),
    /// Remove a thread by id or URL.
    Remove(String),
    /// Bump a thread now after confirmation.
    Now(String),
}

/// Settings subcommand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsAction {
    /// Show current settings.
    Show,
    /// Update one setting.
    Set {
        /// Setting key.
        key: String,
        /// Raw setting value.
        value: String,
    },
}

/// Parsed bot command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// First-run start command (language picker if not yet selected).
    Start,
    /// Open the main menu.
    Menu,
    /// Show command help.
    Help,
    /// Show technical status.
    Status,
    /// Pause background notifications.
    Pause,
    /// Resume background notifications.
    Resume,
    /// List thread subscriptions.
    Subs,
    /// Show a thread card.
    Thread(String),
    /// Subscribe to a thread.
    Watch {
        /// Thread id or URL.
        reference: String,
        /// Optional event selection.
        events: Option<String>,
    },
    /// Unsubscribe from a thread.
    Unwatch(String),
    /// Manage tracked forums.
    Forums(ForumAction),
    /// Manage auto-bump threads.
    Bump(BumpAction),
    /// Show top bumpers.
    Top(Option<String>),
    /// Show recent bumps.
    Bumps(Option<String>),
    /// Show or update settings.
    Settings(SettingsAction),
    /// Show or switch the bot interface language.
    Lang(Option<String>),
    /// Command with invalid arguments.
    Invalid(&'static str),
    /// Unrecognized command.
    Unknown(String),
}

/// Parse a Telegram message into a command. Returns `None` for non-commands.
#[must_use]
pub fn parse_command(text: &str) -> Option<Command> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix('/')?;
    let mut parts = rest.split_whitespace();
    let head = parts.next()?;
    let name = head
        .split_once('@')
        .map_or(head, |(command, _)| command)
        .to_ascii_lowercase();
    let args: Vec<&str> = parts.collect();
    let arg = |index: usize| args.get(index).copied();

    let command = match name.as_str() {
        "start" => Command::Start,
        "menu" => Command::Menu,
        "help" => Command::Help,
        "status" => Command::Status,
        "pause" => Command::Pause,
        "resume" => Command::Resume,
        "subs" => Command::Subs,
        "thread" => match arg(0) {
            Some(reference) => Command::Thread(reference.to_owned()),
            None => Command::Invalid("/thread <url|id>"),
        },
        "watch" => match arg(0) {
            Some(reference) => Command::Watch {
                reference: reference.to_owned(),
                events: arg(1).map(str::to_owned),
            },
            None => Command::Invalid("/watch <url|id> [all|replies|bumps]"),
        },
        "unwatch" => match arg(0) {
            Some(reference) => Command::Unwatch(reference.to_owned()),
            None => Command::Invalid("/unwatch <url|id>"),
        },
        "forums" => match arg(0) {
            None => Command::Forums(ForumAction::List),
            Some(action) => match action.to_ascii_lowercase().as_str() {
                "add" => match arg(1) {
                    Some(id) => Command::Forums(ForumAction::Add(id.to_owned())),
                    None => Command::Invalid("/forums add <id>"),
                },
                "remove" | "del" => match arg(1) {
                    Some(id) => Command::Forums(ForumAction::Remove(id.to_owned())),
                    None => Command::Invalid("/forums remove <id>"),
                },
                "alert" => match (arg(1), arg(2)) {
                    (Some(forum_id), Some(mode)) => Command::Forums(ForumAction::Alert {
                        forum_id: forum_id.to_owned(),
                        mode: mode.to_owned(),
                    }),
                    _ => Command::Invalid("/forums alert <id> off|above|all"),
                },
                "new" => match (arg(1), arg(2)) {
                    (Some(forum_id), Some(enabled)) => Command::Forums(ForumAction::New {
                        forum_id: forum_id.to_owned(),
                        enabled: enabled.to_owned(),
                    }),
                    _ => Command::Invalid("/forums new <id> on|off"),
                },
                _ => Command::Invalid(
                    "/forums [add <id>|remove <id>|alert <id> off|above|all|new <id> on|off]",
                ),
            },
        },
        "bump" => match arg(0) {
            None => Command::Bump(BumpAction::List),
            Some(action) => match action.to_ascii_lowercase().as_str() {
                "add" => match arg(1) {
                    Some(reference) => Command::Bump(BumpAction::Add(reference.to_owned())),
                    None => Command::Invalid("/bump add <url|id>"),
                },
                "remove" | "del" => match arg(1) {
                    Some(reference) => Command::Bump(BumpAction::Remove(reference.to_owned())),
                    None => Command::Invalid("/bump remove <url|id>"),
                },
                "now" => match arg(1) {
                    Some(reference) => Command::Bump(BumpAction::Now(reference.to_owned())),
                    None => Command::Invalid("/bump now <url|id>"),
                },
                _ => Command::Invalid("/bump [add <url|id>|remove <url|id>|now <url|id>]"),
            },
        },
        "top" => match arg(0) {
            Some(raw) if raw.parse::<i64>().is_ok() => Command::Top(Some(raw.to_owned())),
            Some(_) => Command::Invalid("/top [forum_id]"),
            None => Command::Top(None),
        },
        "bumps" => match arg(0) {
            Some(raw) if raw.parse::<i64>().is_ok() => Command::Bumps(Some(raw.to_owned())),
            Some(_) => Command::Invalid("/bumps [forum_id]"),
            None => Command::Bumps(None),
        },
        "settings" => match arg(0) {
            None => Command::Settings(SettingsAction::Show),
            Some(action) if action.eq_ignore_ascii_case("set") => match (arg(1), arg(2)) {
                (Some(key), Some(value)) => Command::Settings(SettingsAction::Set {
                    key: key.to_owned(),
                    value: value.to_owned(),
                }),
                _ => Command::Invalid("/settings set <key> <value>"),
            },
            Some(_) => Command::Invalid("/settings [set <key> <value>]"),
        },
        "lang" => Command::Lang(arg(0).map(str::to_owned)),
        other => Command::Unknown(other.to_owned()),
    };
    Some(command)
}
