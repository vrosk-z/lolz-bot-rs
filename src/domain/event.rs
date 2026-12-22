//! Notification payloads stored in the outbox with deterministic dedup keys.

use serde::{Deserialize, Serialize};

/// Reply preview embedded in a reply notification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplyPreview {
    /// Forum post identifier.
    pub post_id: i64,
    /// Author user identifier.
    pub user_id: i64,
    /// Author username.
    pub username: String,
    /// Post creation timestamp.
    pub post_date: i64,
    /// Plain-text body snippet.
    pub text: String,
}

/// Private message preview embedded in a forum conversation notification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateMessagePreview {
    /// Message identifier.
    pub message_id: i64,
    /// Author user identifier.
    pub user_id: i64,
    /// Author username.
    pub username: String,
    /// Creation timestamp.
    pub created_at: i64,
    /// Cleaned plain-text body.
    pub text: String,
}

/// Notification payload types rendered by the presentation layer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventPayload {
    /// The owner's thread was bumped by the bot.
    OwnBump {
        /// Thread identifier.
        thread_id: i64,
        /// Thread title.
        title: String,
        /// Thread URL.
        view_url: String,
        /// Forum identifier.
        forum_id: i64,
        /// Bump timestamp.
        bump_ts: i64,
        /// Listing position after the bump, when known.
        pos: Option<i64>,
        /// Live position after the bump, when known.
        live_pos: Option<i64>,
        /// Next bump availability timestamp, when known.
        next_available_at: Option<i64>,
    },
    /// A bump detected from a tracked forum listing.
    DetectedBump {
        /// Thread identifier.
        thread_id: i64,
        /// Thread title.
        title: String,
        /// Thread URL.
        view_url: String,
        /// Forum identifier.
        forum_id: i64,
        /// Thread author user identifier.
        user_id: i64,
        /// Thread author username.
        username: String,
        /// Bump timestamp.
        bump_ts: i64,
        /// Observed interval since the previous bump, when known.
        interval_sec: Option<i64>,
        /// Position before the bump, when known.
        pos_before: Option<i64>,
        /// Position after the bump.
        pos_after: i64,
        /// Live position after the bump.
        live_pos_after: i64,
        /// Whether the thread is pinned.
        sticky: bool,
        /// Owner's best position in the forum, when known.
        my_pos: Option<i64>,
        /// Owner's best live position in the forum, when known.
        my_live_pos: Option<i64>,
        /// Whether the bumped thread belongs to the owner.
        own: bool,
    },
    /// A bump observed while polling a watched thread without listing position.
    ThreadBumped {
        /// Thread identifier.
        thread_id: i64,
        /// Thread title.
        title: String,
        /// Thread URL.
        view_url: String,
        /// Forum identifier.
        forum_id: i64,
        /// Thread author user identifier.
        user_id: i64,
        /// Thread author username.
        username: String,
        /// Bump timestamp.
        bump_ts: i64,
    },
    /// One or more new replies in a watched thread.
    NewReplies {
        /// Thread identifier.
        thread_id: i64,
        /// Thread title.
        title: String,
        /// Thread URL.
        view_url: String,
        /// New replies sorted by post id ascending.
        posts: Vec<ReplyPreview>,
    },
    /// A newly created open thread discovered in a tracked forum.
    NewThread {
        /// Thread identifier.
        thread_id: i64,
        /// Thread title.
        title: String,
        /// Thread URL.
        view_url: String,
        /// Forum identifier.
        forum_id: i64,
        /// Forum display title.
        forum_title: String,
        /// Author user identifier.
        user_id: i64,
        /// Author username.
        username: String,
        /// Thread creation timestamp.
        created_at: i64,
        /// Cleaned first-post plain text (may be empty).
        text: String,
    },
    /// One or more new private messages in a forum conversation.
    NewPrivateMessages {
        /// Conversation identifier.
        conversation_id: i64,
        /// Conversation title.
        title: String,
        /// Public conversation URL.
        view_url: String,
        /// Whether the conversation is a group chat.
        is_group: bool,
        /// New messages sorted by id ascending.
        messages: Vec<PrivateMessagePreview>,
    },
}

impl EventPayload {
    /// Stable event kind stored alongside the payload.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::OwnBump { .. } => "own_bump",
            Self::DetectedBump { .. } => "detected_bump",
            Self::ThreadBumped { .. } => "thread_bumped",
            Self::NewReplies { .. } => "new_replies",
            Self::NewThread { .. } => "new_thread",
            Self::NewPrivateMessages { .. } => "new_private_messages",
        }
    }

    /// Deterministic deduplication key.
    #[must_use]
    pub fn dedup_key(&self) -> String {
        match self {
            Self::OwnBump {
                thread_id, bump_ts, ..
            }
            | Self::DetectedBump {
                thread_id, bump_ts, ..
            }
            | Self::ThreadBumped {
                thread_id, bump_ts, ..
            } => format!("bump:{thread_id}:{bump_ts}"),
            Self::NewReplies {
                thread_id, posts, ..
            } => {
                let max_post_id = posts.iter().map(|post| post.post_id).max().unwrap_or(0);
                format!("replies:{thread_id}:{max_post_id}")
            }
            Self::NewThread { thread_id, .. } => format!("new_thread:{thread_id}"),
            Self::NewPrivateMessages {
                conversation_id,
                messages,
                ..
            } => {
                let max_message_id = messages
                    .iter()
                    .map(|message| message.message_id)
                    .max()
                    .unwrap_or(0);
                format!("pm:{conversation_id}:{max_message_id}")
            }
        }
    }
}
