//! Async Lolzteam forum API client.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::Mutex;

use reqwest::StatusCode;
use secrecy::{ExposeSecret, SecretString};
use serde::de::DeserializeOwned;
use serde::Deserialize;

use super::error::LolzError;
use super::models::{
    BumpResponse, ForumDto, ForumResponse, PostDto, PostsResponse, ThreadDto, ThreadResponse,
    ThreadsResponse,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(25);
const MAX_ERROR_MESSAGES: usize = 3;
const MAX_ERROR_CHARS: usize = 180;
const GET_INTERVAL: Duration = Duration::from_millis(200);
const MUTATE_INTERVAL: Duration = Duration::from_secs(2);

struct RateState {
    next_get: Instant,
    next_mutate: Instant,
}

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
    limiter: Arc<Mutex<RateState>>,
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
            limiter: Arc::new(Mutex::new(RateState {
                next_get: Instant::now(),
                next_mutate: Instant::now(),
            })),
        })
    }

    async fn acquire(&self, is_get: bool) {
        let interval = if is_get {
            GET_INTERVAL
        } else {
            MUTATE_INTERVAL
        };
        loop {
            let wait = {
                let mut state = self.limiter.lock().await;
                let now = Instant::now();
                let slot = if is_get {
                    &mut state.next_get
                } else {
                    &mut state.next_mutate
                };
                if *slot <= now {
                    *slot = now + interval;
                    return;
                }
                *slot - now
            };
            tokio::time::sleep(wait).await;
        }
    }

    async fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let is_get = method == reqwest::Method::GET;
        self.acquire(is_get).await;
        self.http
            .request(method, format!("{}{}", self.base_url, path))
            .bearer_auth(self.token.expose_secret())
            .header(reqwest::header::ACCEPT, "application/json")
    }

    async fn observe_rate_headers(&self, response: &reqwest::Response, is_get: bool) {
        let remaining = response
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<i64>().ok());
        if remaining != Some(0) {
            return;
        }
        let reset = response
            .headers()
            .get("x-ratelimit-reset")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<i64>().ok());
        let delay = match reset {
            Some(value) if (1..=3600).contains(&value) => Duration::from_secs(value as u64),
            Some(value) if value > 3600 => {
                let target = Duration::from_secs(value as u64);
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .ok()
                    .map_or(Duration::from_secs(60), |now| {
                        target.saturating_sub(now).min(Duration::from_secs(3600))
                    })
            }
            _ => Duration::from_secs(60),
        };
        let mut state = self.limiter.lock().await;
        let slot = if is_get {
            &mut state.next_get
        } else {
            &mut state.next_mutate
        };
        let target = Instant::now() + delay;
        if target > *slot {
            *slot = target;
        }
    }

    async fn send_json<T: DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
        is_get: bool,
    ) -> Result<T, LolzError> {
        let response = request.send().await.map_err(map_transport_error)?;
        self.observe_rate_headers(&response, is_get).await;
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
                    .await
                    .query(&[("limit", "1".to_owned())]),
                true,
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
            .send_json(
                self.request(reqwest::Method::GET, "/threads")
                    .await
                    .query(&[
                        ("forum_id", forum_id.to_string()),
                        ("page", page.to_string()),
                        ("limit", limit.to_string()),
                    ]),
                true,
            )
            .await?;
        Ok(response.threads)
    }

    /// Fetch a single thread including its bump state.
    pub async fn get_thread(&self, thread_id: i64) -> Result<ThreadDto, LolzError> {
        let response: ThreadResponse = self
            .send_json(
                self.request(reqwest::Method::GET, &format!("/threads/{thread_id}"))
                    .await,
                true,
            )
            .await?;
        Ok(response.thread)
    }

    /// Fetch the newest posts of a thread.
    pub async fn get_posts(&self, thread_id: i64, limit: u32) -> Result<Vec<PostDto>, LolzError> {
        let response: PostsResponse = self
            .send_json(
                self.request(reqwest::Method::GET, "/posts").await.query(&[
                    ("thread_id", thread_id.to_string()),
                    ("order", "post_date".to_owned()),
                    ("direction", "desc".to_owned()),
                    ("limit", limit.to_string()),
                ]),
                true,
            )
            .await?;
        Ok(response.posts)
    }

    /// Fetch one page of the newest posts of a thread.
    pub async fn get_posts_page(
        &self,
        thread_id: i64,
        page: u32,
        limit: u32,
    ) -> Result<Vec<PostDto>, LolzError> {
        let response: PostsResponse = self
            .send_json(
                self.request(reqwest::Method::GET, "/posts").await.query(&[
                    ("thread_id", thread_id.to_string()),
                    ("order", "post_date".to_owned()),
                    ("direction", "desc".to_owned()),
                    ("page", page.to_string()),
                    ("limit", limit.to_string()),
                ]),
                true,
            )
            .await?;
        Ok(response.posts)
    }

    /// Fetch forum metadata.
    pub async fn get_forum(&self, forum_id: i64) -> Result<ForumDto, LolzError> {
        let response: ForumResponse = self
            .send_json(
                self.request(reqwest::Method::GET, &format!("/forums/{forum_id}"))
                    .await,
                true,
            )
            .await?;
        Ok(response.forum)
    }

    /// Bump a thread. Requires the `post` token scope.
    pub async fn bump_thread(&self, thread_id: i64) -> Result<BumpResponse, LolzError> {
        self.send_json(
            self.request(reqwest::Method::POST, &format!("/threads/{thread_id}/bump"))
                .await,
            false,
        )
        .await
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
