//! Async Lolzteam forum API client.

use std::fmt;
use std::time::Duration;

use reqwest::StatusCode;
use secrecy::{ExposeSecret, SecretString};
use serde::de::DeserializeOwned;
use serde::Deserialize;

use super::error::LolzError;
use super::models::{
    BumpResponse, ConversationDto, ConversationMessageDto, ConversationMessageResponse,
    ConversationMessagesResponse, ConversationResponse, ConversationsResponse, FindUsersResponse,
    ForumDto, ForumResponse, PostDto, PostsResponse, SaveChangesResponse, ThreadDto,
    ThreadResponse, ThreadsResponse, UserDto,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(25);
const MAX_ERROR_MESSAGES: usize = 3;
const MAX_ERROR_CHARS: usize = 180;

#[derive(Deserialize)]
struct ErrorBody {
    #[serde(default)]
    errors: Vec<String>,
}

/// Lolzteam API client. `Debug` never reveals the bearer token.
pub struct LolzClient {
    http: reqwest::Client,
    base_url: String,
    token: SecretString,
}

impl fmt::Debug for LolzClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("LolzClient([redacted])")
    }
}

impl LolzClient {
    /// Build a client for `base_url` authenticated with a bearer token.
    pub fn new(token: SecretString, base_url: &str) -> Result<Self, LolzError> {
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .user_agent("lolz-bot/0.1")
            .build()
            .map_err(|_| LolzError::Transport)?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_owned(),
            token,
        })
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{}", self.base_url, path))
            .bearer_auth(self.token.expose_secret())
            .header(reqwest::header::ACCEPT, "application/json")
    }

    async fn send_json<T: DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<T, LolzError> {
        let response = request.send().await.map_err(map_transport_error)?;
        let status = response.status();
        let retry_after_sec = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<i64>().ok());
        let body = response.text().await.map_err(|_| LolzError::Transport)?;

        if !status.is_success() {
            return Err(classify_error(status, retry_after_sec, &body));
        }
        serde_json::from_str(&body).map_err(|_| LolzError::Decode)
    }

    /// Verify that the bearer token is accepted by a minimal read request.
    pub async fn check(&self) -> Result<(), LolzError> {
        let _: ThreadsResponse = self
            .send_json(
                self.request(reqwest::Method::GET, "/threads")
                    .query(&[("limit", "1".to_owned())]),
            )
            .await?;
        Ok(())
    }

    /// Fetch one page of a forum listing in default display order.
    pub async fn list_threads(
        &self,
        forum_id: i64,
        page: u32,
        limit: u32,
    ) -> Result<Vec<ThreadDto>, LolzError> {
        let response: ThreadsResponse = self
            .send_json(self.request(reqwest::Method::GET, "/threads").query(&[
                ("forum_id", forum_id.to_string()),
                ("page", page.to_string()),
                ("limit", limit.to_string()),
            ]))
            .await?;
        Ok(response.threads)
    }

    /// Fetch a single thread including its bump state.
    pub async fn get_thread(&self, thread_id: i64) -> Result<ThreadDto, LolzError> {
        let response: ThreadResponse = self
            .send_json(self.request(reqwest::Method::GET, &format!("/threads/{thread_id}")))
            .await?;
        Ok(response.thread)
    }

    /// Fetch the newest posts of a thread.
    pub async fn get_posts(&self, thread_id: i64, limit: u32) -> Result<Vec<PostDto>, LolzError> {
        let response: PostsResponse = self
            .send_json(self.request(reqwest::Method::GET, "/posts").query(&[
                ("thread_id", thread_id.to_string()),
                ("order", "post_date".to_owned()),
                ("direction", "desc".to_owned()),
                ("limit", limit.to_string()),
            ]))
            .await?;
        Ok(response.posts)
    }

    /// Fetch forum metadata.
    pub async fn get_forum(&self, forum_id: i64) -> Result<ForumDto, LolzError> {
        let response: ForumResponse = self
            .send_json(self.request(reqwest::Method::GET, &format!("/forums/{forum_id}")))
            .await?;
        Ok(response.forum)
    }

    /// Bump a thread. Requires the `post` token scope.
    pub async fn bump_thread(&self, thread_id: i64) -> Result<BumpResponse, LolzError> {
        self.send_json(self.request(reqwest::Method::POST, &format!("/threads/{thread_id}/bump")))
            .await
    }

    /// Fetch one page of the account's private conversations.
    ///
    /// Requires the `read` and `conversate` scopes.
    pub async fn list_conversations(
        &self,
        page: u32,
        limit: u32,
    ) -> Result<Vec<ConversationDto>, LolzError> {
        let response: ConversationsResponse = self
            .send_json(
                self.request(reqwest::Method::GET, "/conversations")
                    .query(&[("page", page.to_string()), ("limit", limit.to_string())]),
            )
            .await?;
        Ok(response.conversations)
    }

    /// Fetch a single private conversation.
    pub async fn get_conversation(
        &self,
        conversation_id: i64,
    ) -> Result<Option<ConversationDto>, LolzError> {
        let response: ConversationResponse = self
            .send_json(self.request(
                reqwest::Method::GET,
                &format!("/conversations/{conversation_id}"),
            ))
            .await?;
        Ok(response.conversation)
    }

    /// Fetch one page of conversation messages in the requested order.
    ///
    /// `order` is `natural` (oldest first) or `natural_reverse` (newest first).
    pub async fn get_conversation_messages(
        &self,
        conversation_id: i64,
        page: u32,
        limit: u32,
        order: &str,
    ) -> Result<Vec<ConversationMessageDto>, LolzError> {
        let response: ConversationMessagesResponse = self
            .send_json(
                self.request(
                    reqwest::Method::GET,
                    &format!("/conversations/{conversation_id}/messages"),
                )
                .query(&[
                    ("page", page.to_string()),
                    ("limit", limit.to_string()),
                    ("order", order.to_owned()),
                ]),
            )
            .await?;
        Ok(response.messages)
    }

    /// Send a private message. Requires the `post` and `conversate` scopes.
    pub async fn send_conversation_message(
        &self,
        conversation_id: i64,
        body: &str,
        reply_message_id: Option<i64>,
    ) -> Result<Option<ConversationMessageDto>, LolzError> {
        let payload = match reply_message_id {
            Some(reply_id) => serde_json::json!({
                "message_body": body,
                "reply_message_id": reply_id,
            }),
            None => serde_json::json!({"message_body": body}),
        };
        let response: ConversationMessageResponse = self
            .send_json(
                self.request(
                    reqwest::Method::POST,
                    &format!("/conversations/{conversation_id}/messages"),
                )
                .json(&payload),
            )
            .await?;
        Ok(response.message)
    }

    /// Start or reopen a personal conversation with a user.
    pub async fn start_conversation(&self, user_id: i64) -> Result<ConversationDto, LolzError> {
        let payload = serde_json::json!({"user_id": user_id});
        let response: ConversationResponse = self
            .send_json(
                self.request(reqwest::Method::POST, "/conversations/start")
                    .json(&payload),
            )
            .await?;
        response.conversation.ok_or(LolzError::Decode)
    }

    /// Mark a conversation as read.
    pub async fn mark_conversation_read(&self, conversation_id: i64) -> Result<(), LolzError> {
        let _: SaveChangesResponse = self
            .send_json(self.request(
                reqwest::Method::POST,
                &format!("/conversations/{conversation_id}/read"),
            ))
            .await?;
        Ok(())
    }

    /// Find users by username prefix.
    pub async fn find_users(&self, username: &str) -> Result<Vec<UserDto>, LolzError> {
        let response: FindUsersResponse = self
            .send_json(
                self.request(reqwest::Method::GET, "/users/find")
                    .query(&[("username", username)]),
            )
            .await?;
        Ok(response.users)
    }
}

fn map_transport_error(error: reqwest::Error) -> LolzError {
    if error.is_timeout() {
        LolzError::Timeout
    } else {
        LolzError::Transport
    }
}

fn extract_errors(body: &str) -> String {
    let parsed = serde_json::from_str::<ErrorBody>(body).ok();
    let messages: Vec<String> = parsed
        .map(|error| error.errors)
        .unwrap_or_default()
        .into_iter()
        .take(MAX_ERROR_MESSAGES)
        .map(|message| {
            let single_line = message.split_whitespace().collect::<Vec<_>>().join(" ");
            if single_line.chars().count() > MAX_ERROR_CHARS {
                single_line.chars().take(MAX_ERROR_CHARS).collect()
            } else {
                single_line
            }
        })
        .filter(|message| !message.is_empty())
        .collect();
    if messages.is_empty() {
        "no error details".to_owned()
    } else {
        messages.join("; ")
    }
}

fn classify_error(status: StatusCode, retry_after_sec: Option<i64>, body: &str) -> LolzError {
    let errors = extract_errors(body);
    match status.as_u16() {
        401 => LolzError::Unauthorized,
        403 => LolzError::Forbidden { errors },
        404 => LolzError::NotFound,
        429 => LolzError::RateLimited { retry_after_sec },
        400 => LolzError::BadRequest { errors },
        code if (500..=599).contains(&code) => LolzError::Server { status: code },
        code => LolzError::Api {
            status: code,
            errors,
        },
    }
}
