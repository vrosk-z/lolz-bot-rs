//! Thread subscription event selection.

/// Which events a thread subscription delivers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WatchEvents {
    /// Notify on new replies.
    pub replies: bool,
    /// Notify when the thread is bumped.
    pub bumps: bool,
}

impl WatchEvents {
    /// Both replies and bumps.
    pub const ALL: Self = Self {
        replies: true,
        bumps: true,
    };

    /// Parse `all`, `replies`, `bumps`, or a comma-separated combination.
    pub fn parse(raw: &str) -> Result<Self, WatchEventsError> {
        let mut events = Self {
            replies: false,
            bumps: false,
        };
        let mut any = false;
        for token in raw
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
        {
            match token.to_ascii_lowercase().as_str() {
                "all" => {
                    events.replies = true;
                    events.bumps = true;
                    any = true;
                }
                "replies" | "reply" => {
                    events.replies = true;
                    any = true;
                }
                "bumps" | "bump" => {
                    events.bumps = true;
                    any = true;
                }
                _ => return Err(WatchEventsError),
            }
        }
        if any {
            Ok(events)
        } else {
            Err(WatchEventsError)
        }
    }

    /// Compact localized label for views.
    #[must_use]
    pub const fn label(self, lang: super::i18n::Lang) -> &'static str {
        match (self.replies, self.bumps) {
            (true, true) => lang.pick("ответы и бампы", "replies and bumps"),
            (true, false) => lang.pick("только ответы", "replies only"),
            (false, true) => lang.pick("только бампы", "bumps only"),
            (false, false) => lang.pick("ничего", "none"),
        }
    }
}

/// Invalid subscription event selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("events must be all, replies, bumps, or a comma-separated combination")]
pub struct WatchEventsError;
