//! Telegram Bot API transport backed by frankenstein.

use std::fmt;
use std::time::Duration;

use frankenstein::client_reqwest::Bot;
use frankenstein::methods::{
    AnswerCallbackQueryParams, DeleteWebhookParams, EditMessageTextParams, GetUpdatesParams,
    SendMessageParams, SetMyCommandsParams,
};
use frankenstein::types::{
    AllowedUpdate, BotCommand, BotFullInfo, ChatId, InlineKeyboardMarkup, LinkPreviewOptions,
    Message, ReplyMarkup,
};
use frankenstein::updates::Update;
use frankenstein::{AsyncTelegramApi as _, ParseMode};
use secrecy::{ExposeSecret, SecretString};

use super::error::TelegramError;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(40);

/// Telegram client. `Debug` never reveals the token-bearing API URL.
pub struct TelegramClient {
    bot: Bot,
}

impl fmt::Debug for TelegramClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TelegramClient([redacted])")
    }
}

fn sanitize_description(raw: &str) -> String {
    let single_line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if single_line.is_empty() {
        return "no error details".to_owned();
    }
    if single_line.chars().count() > 180 {
        let mut truncated: String = single_line.chars().take(179).collect();
        truncated.push('…');
        truncated
    } else {
        single_line
    }
}

fn classify_api_error(code: u64, retry_after: Option<u32>, description: &str) -> TelegramError {
    match code {
        401 => TelegramError::Unauthorized,
        403 => TelegramError::Forbidden,
        409 => TelegramError::Conflict,
        429 => TelegramError::RateLimited { retry_after },
        400 => TelegramError::BadRequest {
            description: sanitize_description(description),
        },
        500..=599 => TelegramError::Server,
        other => TelegramError::Api {
            code: u16::try_from(other).unwrap_or(u16::MAX),
        },
    }
}

fn map_reqwest_error(error: &reqwest::Error) -> TelegramError {
    if error.is_timeout() {
        TelegramError::Timeout
    } else if error.is_connect() {
        TelegramError::Connect
    } else {
        TelegramError::Transport
    }
}

impl From<frankenstein::Error> for TelegramError {
    fn from(error: frankenstein::Error) -> Self {
        match error {
            frankenstein::Error::Api(api) => classify_api_error(
                api.error_code,
                api.parameters
                    .and_then(|parameters| parameters.retry_after)
                    .map(u32::from),
                &api.description,
            ),
            frankenstein::Error::HttpReqwest(error) => map_reqwest_error(&error),
            frankenstein::Error::JsonDecode { .. } | frankenstein::Error::JsonEncode { .. } => {
                Self::Decode
            }
            _ => Self::Transport,
        }
    }
}

impl TelegramClient {
    /// Build a client for `base_url` (normally `https://api.telegram.org`).
    pub fn new(token: SecretString, base_url: &str) -> Result<Self, TelegramError> {
        let parsed = url::Url::parse(base_url).map_err(|_| TelegramError::Connect)?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host().is_none() {
            return Err(TelegramError::Connect);
        }
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|_| TelegramError::Transport)?;
        let api_url = format!(
            "{}/bot{}",
            base_url.trim_end_matches('/'),
            token.expose_secret()
        );
        let bot = Bot::builder().api_url(api_url).client(http).build();
        Ok(Self { bot })
    }

    /// Validate the token and fetch bot identity.
    pub async fn get_me(&self) -> Result<BotFullInfo, TelegramError> {
        Ok(self.bot.get_me().await?.result)
    }

    /// Remove any webhook so long polling can start.
    pub async fn delete_webhook(&self) -> Result<(), TelegramError> {
        self.bot
            .delete_webhook(&DeleteWebhookParams {
                drop_pending_updates: Some(false),
            })
            .await?;
        Ok(())
    }

    /// Register the slash command menu.
    pub async fn set_my_commands(
        &self,
        commands: &[(String, String)],
    ) -> Result<(), TelegramError> {
        let params = SetMyCommandsParams {
            commands: commands
                .iter()
                .map(|(command, description)| BotCommand {
                    command: command.clone(),
                    description: description.clone(),
                    is_ephemeral: None,
                })
                .collect(),
            scope: None,
            language_code: None,
        };
        self.bot.set_my_commands(&params).await?;
        Ok(())
    }

    /// Long-poll for message and callback updates.
    pub async fn get_updates(
        &self,
        offset: Option<i64>,
        limit: u32,
        timeout_secs: u32,
    ) -> Result<Vec<Update>, TelegramError> {
        let params = GetUpdatesParams {
            offset,
            limit: Some(limit),
            timeout: Some(timeout_secs),
            allowed_updates: Some(vec![AllowedUpdate::Message, AllowedUpdate::CallbackQuery]),
        };
        Ok(self.bot.get_updates(&params).await?.result)
    }

    /// Send an HTML-formatted message with an optional inline keyboard.
    pub async fn send_message(
        &self,
        chat_id: i64,
        text: &str,
        keyboard: Option<InlineKeyboardMarkup>,
    ) -> Result<Message, TelegramError> {
        let params = SendMessageParams {
            business_connection_id: None,
            chat_id: Some(ChatId::Integer(chat_id)),
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: None,
            text: text.to_owned(),
            parse_mode: Some(ParseMode::Html),
            entities: None,
            link_preview_options: Some(LinkPreviewOptions {
                is_disabled: Some(true),
                url: None,
                prefer_small_media: None,
                prefer_large_media: None,
                show_above_text: None,
            }),
            disable_notification: Some(false),
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: keyboard.map(ReplyMarkup::InlineKeyboardMarkup),
        };
        Ok(self.bot.send_message(&params).await?.result)
    }

    /// Edit an HTML message in place. Editing to identical content is a no-op.
    pub async fn edit_message_text(
        &self,
        chat_id: i64,
        message_id: i32,
        text: &str,
        keyboard: Option<InlineKeyboardMarkup>,
    ) -> Result<(), TelegramError> {
        let params = EditMessageTextParams {
            business_connection_id: None,
            chat_id: Some(ChatId::Integer(chat_id)),
            message_id: Some(message_id),
            inline_message_id: None,
            text: Some(text.to_owned()),
            parse_mode: Some(ParseMode::Html),
            entities: None,
            link_preview_options: Some(LinkPreviewOptions {
                is_disabled: Some(true),
                url: None,
                prefer_small_media: None,
                prefer_large_media: None,
                show_above_text: None,
            }),
            rich_message: None,
            reply_markup: keyboard,
        };
        match self.bot.edit_message_text(&params).await {
            Ok(_) => Ok(()),
            Err(frankenstein::Error::Api(api))
                if api.error_code == 400 && api.description.contains("message is not modified") =>
            {
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Acknowledge a callback query with an optional toast.
    pub async fn answer_callback_query(
        &self,
        callback_query_id: &str,
        text: Option<&str>,
    ) -> Result<(), TelegramError> {
        let params = AnswerCallbackQueryParams {
            callback_query_id: callback_query_id.to_owned(),
            text: text.map(str::to_owned),
            show_alert: None,
            url: None,
            cache_time: None,
        };
        self.bot.answer_callback_query(&params).await?;
        Ok(())
    }
}
