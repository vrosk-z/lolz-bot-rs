//! Telegram update router: commands, callbacks, and owner authorization.

use std::sync::Arc;

use frankenstein::types::{CallbackQuery, MaybeInaccessibleMessage, Message};
use frankenstein::updates::{Update, UpdateContent};
use tokio_util::sync::CancellationToken;

use crate::bot::commands::{
    parse_command, BumpAction, Command, ForumAction, PmAction, SettingsAction,
};
use crate::context::AppContext;
use crate::domain::bump::is_bump_due;
use crate::domain::callback::Callback;
use crate::domain::settings::{parse_watch_events_or_all, AlertMode};
use crate::domain::subscription::WatchEvents;
use crate::domain::text::{html_escape, truncate_chars};
use crate::domain::thread::ThreadInfo;
use crate::domain::thread_ref::{parse_thread_ref, ThreadRefError};
use crate::jobs::bumper::{manual_bump, ManualBumpOutcome};
use crate::lolz::models::{ConversationMessageDto, UserDto};
use crate::lolz::LolzError;
use crate::presentation::time::fmt_datetime_msk;
use crate::presentation::views::{
    render_bump_confirm, render_bump_list, render_conversation, render_conversations,
    render_forums, render_help, render_menu, render_positions, render_recent_bumps,
    render_settings, render_status, render_subscriptions, render_thread_card, render_top,
    BumpThreadView, MenuData, RenderedView, StatusData, SubscriptionView, ThreadCard,
};
use crate::storage::state::{
    STATE_LAST_BUMP_ERROR, STATE_LAST_PM_AT, STATE_LAST_PM_ERROR, STATE_LAST_POLL_AT,
    STATE_LAST_POLL_ERROR, STATE_LAST_TRACK_AT, STATE_LAST_TRACK_ERROR, STATE_TG_OFFSET,
};
use crate::storage::{now_epoch, StorageError};
use crate::telegram::markup::{callback_button, keyboard, url_button};
use crate::telegram::TelegramError;

const POLL_TIMEOUT_SECS: u32 = 25;
const PM_LIST_LIMIT: u32 = 10;
const PM_MESSAGE_FETCH_LIMIT: u32 = 20;
const PM_SHOW_MESSAGES: usize = 8;

/// Run the Telegram long-polling loop until cancelled or the bot stops.
pub async fn run_bot(ctx: Arc<AppContext>, cancel: CancellationToken) -> Result<(), TelegramError> {
    ctx.tg.delete_webhook().await?;
    let me = ctx.tg.get_me().await?;
    tracing::info!(username = %me.username.unwrap_or_default(), "telegram bot connected");
    let commands = vec![
        ("menu".to_owned(), "Панель управления".to_owned()),
        ("thread".to_owned(), "Карточка темы".to_owned()),
        ("watch".to_owned(), "Подписка на тему".to_owned()),
        ("unwatch".to_owned(), "Отписаться от темы".to_owned()),
        ("subs".to_owned(), "Мои подписки".to_owned()),
        ("forums".to_owned(), "Разделы и алерты".to_owned()),
        ("bump".to_owned(), "Автобамп тем".to_owned()),
        ("top".to_owned(), "Топ бамперов".to_owned()),
        ("bumps".to_owned(), "Последние бампы".to_owned()),
        ("pm".to_owned(), "Личные сообщения".to_owned()),
        ("settings".to_owned(), "Настройки".to_owned()),
        ("status".to_owned(), "Статус".to_owned()),
    ];
    if let Err(error) = ctx.tg.set_my_commands(&commands).await {
        tracing::warn!(%error, "failed to register telegram commands");
    }

    let mut offset = ctx.db.get_state_i64(STATE_TG_OFFSET).await.ok().flatten();
    let mut backoff_secs: u64 = 3;

    loop {
        let result = tokio::select! {
            () = cancel.cancelled() => return Ok(()),
            result = ctx.tg.get_updates(offset, 100, POLL_TIMEOUT_SECS) => result,
        };
        match result {
            Ok(updates) => {
                backoff_secs = 3;
                for update in updates {
                    let next_offset = i64::from(update.update_id).saturating_add(1);
                    handle_update(&ctx, update).await;
                    offset = Some(next_offset);
                    let now = now_epoch();
                    if let Err(error) = ctx
                        .db
                        .set_state_i64(STATE_TG_OFFSET, next_offset, now)
                        .await
                    {
                        tracing::warn!(%error, "failed to persist telegram offset");
                    }
                }
                tokio::task::yield_now().await;
            }
            Err(TelegramError::Unauthorized) => {
                tracing::error!("telegram rejected the bot token");
                return Err(TelegramError::Unauthorized);
            }
            Err(TelegramError::Conflict) => {
                tracing::error!("another process is polling this bot token");
                return Err(TelegramError::Conflict);
            }
            Err(TelegramError::RateLimited { retry_after }) => {
                let delay = u64::from(retry_after.unwrap_or(1).clamp(1, 60));
                tracing::warn!(delay, "telegram rate limited polling");
                if !crate::jobs::cancellable_sleep(&cancel, delay).await {
                    return Ok(());
                }
            }
            Err(TelegramError::Timeout) => {}
            Err(error) => {
                tracing::warn!(%error, backoff_secs, "telegram polling error");
                if !crate::jobs::cancellable_sleep(&cancel, backoff_secs).await {
                    return Ok(());
                }
                backoff_secs = (backoff_secs.saturating_mul(2)).min(60);
            }
        }
    }
}

async fn handle_update(ctx: &AppContext, update: Update) {
    match update.content {
        UpdateContent::Message(message) => handle_message(ctx, &message).await,
        UpdateContent::CallbackQuery(query) => handle_callback(ctx, &query).await,
        _ => {}
    }
}

fn is_admin_user(user_id: u64, admin_id: i64) -> bool {
    i64::try_from(user_id).ok() == Some(admin_id)
}

fn message_authorized(message: &Message, admin_id: i64) -> bool {
    let from_ok = message
        .from
        .as_ref()
        .is_some_and(|user| is_admin_user(user.id, admin_id));
    from_ok && message.chat.id == admin_id
}

async fn handle_message(ctx: &AppContext, message: &Message) {
    if !message_authorized(message, ctx.admin_id) {
        tracing::warn!("ignored message from unauthorized chat or user");
        return;
    }
    let text = message.text.as_deref().unwrap_or("").trim();
    if !text.starts_with('/') {
        reply_text(ctx, "Панель: /menu · справка: /help").await;
        return;
    }
    let Some(command) = parse_command(text) else {
        return;
    };
    if let Err(error) = dispatch_command(ctx, command).await {
        tracing::warn!(%error, "command handler failed");
        reply_text(ctx, "Внутренняя ошибка базы данных. Подробности в логах.").await;
    }
}

async fn dispatch_command(ctx: &AppContext, command: Command) -> Result<(), StorageError> {
    let now = now_epoch();
    match command {
        Command::Menu => {
            let data = load_menu_data(ctx).await?;
            reply_view(ctx, render_menu(&data, now)).await;
        }
        Command::Help => {
            reply_text(ctx, render_help()).await;
        }
        Command::Status => {
            let data = load_status_data(ctx).await?;
            reply_view(ctx, render_status(&data)).await;
        }
        Command::Pause => {
            ctx.db.set_paused(true, now).await?;
            reply_text(
                ctx,
                "⏸ Уведомления поставлены на паузу. /resume чтобы возобновить.",
            )
            .await;
        }
        Command::Resume => {
            ctx.db.set_paused(false, now).await?;
            reply_text(ctx, "▶ Уведомления возобновлены.").await;
        }
        Command::Subs => {
            let views = load_subscription_views(ctx).await?;
            reply_view(ctx, render_subscriptions(&views)).await;
        }
        Command::Thread(reference) => handle_thread_command(ctx, &reference, now).await?,
        Command::Watch { reference, events } => {
            handle_watch_command(ctx, &reference, events.as_deref(), now).await?;
        }
        Command::Unwatch(reference) => handle_unwatch_command(ctx, &reference).await?,
        Command::Forums(action) => handle_forums_command(ctx, action, now).await?,
        Command::Bump(action) => handle_bump_command(ctx, action, now).await?,
        Command::Top(forum) => {
            handle_top_command(ctx, forum.as_deref(), false, now).await?;
        }
        Command::Bumps(forum) => {
            handle_top_command(ctx, forum.as_deref(), true, now).await?;
        }
        Command::Pm(action) => {
            handle_pm_command(ctx, action).await?;
        }
        Command::Settings(action) => handle_settings_command(ctx, action, now).await?,
        Command::Invalid(usage) => {
            reply_text(
                ctx,
                format!("Использование: <code>{}</code>", html_escape(usage)),
            )
            .await;
        }
        Command::Unknown(name) => {
            reply_text(
                ctx,
                format!(
                    "Неизвестная команда <code>/{}</code>. Справка: /help",
                    html_escape(&name)
                ),
            )
            .await;
        }
    }
    Ok(())
}

fn parse_ref(raw: &str) -> Result<i64, String> {
    parse_thread_ref(raw)
        .map(|id| id.get())
        .map_err(|error| match error {
            ThreadRefError::Empty => "пустая ссылка".to_owned(),
            ThreadRefError::InvalidUrl => "это не ссылка на тему и не числовой ID".to_owned(),
            ThreadRefError::UnsupportedHost => {
                "ссылка должна вести на lolz.team, lolz.live или lolz.guru".to_owned()
            }
            ThreadRefError::InvalidPath => "в ссылке нет пути /threads/<id>".to_owned(),
            ThreadRefError::InvalidId => "ID темы должен быть положительным числом".to_owned(),
        })
}

async fn reply_text(ctx: &AppContext, text: impl Into<String>) {
    if let Err(error) = ctx.tg.send_message(ctx.admin_id, &text.into(), None).await {
        tracing::warn!(%error, "failed to send telegram message");
    }
}

async fn reply_view(ctx: &AppContext, view: RenderedView) {
    if let Err(error) = ctx
        .tg
        .send_message(ctx.admin_id, &view.text, view.keyboard)
        .await
    {
        tracing::warn!(%error, "failed to send telegram message");
    }
}

async fn show_view(ctx: &AppContext, target: Option<(i64, i32)>, view: RenderedView) {
    if let Some((chat_id, message_id)) = target {
        match ctx
            .tg
            .edit_message_text(chat_id, message_id, &view.text, view.keyboard.clone())
            .await
        {
            Ok(()) => return,
            Err(error) => {
                tracing::warn!(%error, "failed to edit message; sending a new one");
            }
        }
    }
    if let Err(error) = ctx
        .tg
        .send_message(ctx.admin_id, &view.text, view.keyboard)
        .await
    {
        tracing::warn!(%error, "failed to send telegram message");
    }
}

fn back_keyboard() -> frankenstein::types::InlineKeyboardMarkup {
    keyboard(vec![vec![callback_button(
        "🏠 Меню",
        Callback::Menu.encode(),
    )]])
}

async fn load_menu_data(ctx: &AppContext) -> Result<MenuData, StorageError> {
    let settings = ctx.db.runtime_settings().await?;
    let subscriptions = ctx.db.list_subscriptions().await?.len();
    let forums = ctx.db.list_forums().await?;
    let default_forum = forums.first().map(|forum| forum.forum_id);
    let bump_threads = load_bump_views(ctx).await?;
    let pending_events = ctx.db.pending_outbox_count().await?;
    let last_poll_at = ctx.db.get_state_i64(STATE_LAST_POLL_AT).await?;
    let last_track_at = ctx.db.get_state_i64(STATE_LAST_TRACK_AT).await?;
    let last_error = first_error([
        ctx.db.get_state(STATE_LAST_POLL_ERROR).await?,
        ctx.db.get_state(STATE_LAST_TRACK_ERROR).await?,
        ctx.db.get_state(STATE_LAST_BUMP_ERROR).await?,
        ctx.db.get_state(STATE_LAST_PM_ERROR).await?,
    ]);
    Ok(MenuData {
        paused: settings.paused,
        subscriptions,
        forums: forums.len(),
        pending_events,
        bump_threads,
        default_forum,
        last_poll_at,
        last_track_at,
        last_error,
    })
}

fn first_error(errors: [Option<String>; 4]) -> Option<String> {
    errors
        .into_iter()
        .flatten()
        .find(|value| !value.trim().is_empty())
}

async fn load_status_data(ctx: &AppContext) -> Result<StatusData, StorageError> {
    let settings = ctx.db.runtime_settings().await?;
    let subscriptions = ctx.db.list_subscriptions().await?.len();
    let forums = ctx.db.list_forums().await?.len();
    let bump_threads = ctx.db.list_bump_threads().await?.len();
    let pending_events = ctx.db.pending_outbox_count().await?;
    let tg_offset = ctx.db.get_state_i64(STATE_TG_OFFSET).await?.unwrap_or(0);
    let last_poll_at = ctx.db.get_state_i64(STATE_LAST_POLL_AT).await?;
    let last_track_at = ctx.db.get_state_i64(STATE_LAST_TRACK_AT).await?;
    let last_pm_at = ctx.db.get_state_i64(STATE_LAST_PM_AT).await?;
    let clean = |value: Option<String>| value.filter(|text| !text.trim().is_empty());
    let last_poll_error = clean(ctx.db.get_state(STATE_LAST_POLL_ERROR).await?);
    let last_track_error = clean(ctx.db.get_state(STATE_LAST_TRACK_ERROR).await?);
    let last_bump_error = clean(ctx.db.get_state(STATE_LAST_BUMP_ERROR).await?);
    let last_pm_error = clean(ctx.db.get_state(STATE_LAST_PM_ERROR).await?);
    Ok(StatusData {
        pm_alerts: settings.pm_alerts,
        settings,
        subscriptions,
        forums,
        bump_threads,
        pending_events,
        tg_offset,
        last_poll_at,
        last_track_at,
        last_poll_error,
        last_track_error,
        last_bump_error,
        last_pm_at,
        last_pm_error,
    })
}

async fn load_subscription_views(ctx: &AppContext) -> Result<Vec<SubscriptionView>, StorageError> {
    let subscriptions = ctx.db.list_subscriptions().await?;
    let mut views = Vec::with_capacity(subscriptions.len());
    for subscription in subscriptions {
        let record = ctx.db.get_thread(subscription.thread_id).await?;
        let (title, view_url) = record
            .map(|row| (row.title, row.view_url))
            .unwrap_or_default();
        views.push(SubscriptionView {
            subscription,
            title,
            view_url,
        });
    }
    Ok(views)
}

async fn load_bump_views(ctx: &AppContext) -> Result<Vec<BumpThreadView>, StorageError> {
    let rows = ctx.db.list_bump_threads().await?;
    let mut views = Vec::with_capacity(rows.len());
    for row in &rows {
        let record = ctx.db.get_thread(row.thread_id).await?;
        views.push(BumpThreadView::from_parts(row, record.as_ref()));
    }
    Ok(views)
}

async fn reply_thread_fetch_error(
    ctx: &AppContext,
    thread_id: i64,
    error: crate::lolz::LolzError,
) -> Result<(), StorageError> {
    if matches!(error, crate::lolz::LolzError::NotFound) {
        let forum_title = match ctx.db.get_forum(thread_id).await? {
            Some(forum) => Some(forum.title),
            None => ctx.lolz.get_forum(thread_id).await.ok().map(|f| f.title),
        };
        if let Some(title) = forum_title {
            let label = if title.trim().is_empty() {
                format!("раздел {thread_id}")
            } else {
                title.trim().to_owned()
            };
            reply_text(
                ctx,
                format!(
                    "<code>{thread_id}</code> это ID раздела (<b>{}</b>), а не темы.\n\
                     Уведомления о новых темах и бампах раздела настраиваются в /forums.",
                    html_escape(&label)
                ),
            )
            .await;
            return Ok(());
        }
        reply_text(ctx, format!("Тема <code>{thread_id}</code> не найдена.")).await;
        return Ok(());
    }
    reply_text(
        ctx,
        format!(
            "Не удалось получить тему: {}",
            html_escape(&error.to_string())
        ),
    )
    .await;
    Ok(())
}

async fn handle_thread_command(
    ctx: &AppContext,
    reference: &str,
    now: i64,
) -> Result<(), StorageError> {
    let thread_id = match parse_ref(reference) {
        Ok(id) => id,
        Err(error) => {
            reply_text(
                ctx,
                format!("Не удалось распознать тему: {}.", html_escape(&error)),
            )
            .await;
            return Ok(());
        }
    };
    let dto = match ctx.lolz.get_thread(thread_id).await {
        Ok(dto) => dto,
        Err(error) => {
            reply_thread_fetch_error(ctx, thread_id, error).await?;
            return Ok(());
        }
    };
    let info = ThreadInfo::from(&dto);
    ctx.db.upsert_thread_meta(&info, now).await?;
    let watched = ctx
        .db
        .get_subscription(thread_id)
        .await?
        .map(|subscription| subscription.events());
    let forum_tracked = ctx.db.get_forum(info.forum_id).await?.is_some();
    let auto_bump = ctx.db.get_bump_thread(thread_id).await?.is_some();
    let cached = ctx.db.get_thread(thread_id).await?;
    let card = ThreadCard {
        info,
        watched,
        forum_tracked,
        auto_bump,
        pos: cached.as_ref().and_then(|row| row.pos),
        live_pos: cached.as_ref().and_then(|row| row.live_pos),
    };
    reply_view(ctx, render_thread_card(&card)).await;
    Ok(())
}

async fn baseline_post_id(
    ctx: &AppContext,
    info: &ThreadInfo,
) -> Result<i64, crate::lolz::LolzError> {
    if info.last_post_id > 0 {
        return Ok(info.last_post_id);
    }
    let posts = ctx.lolz.get_posts(info.thread_id, 1).await?;
    Ok(posts.iter().map(|post| post.post_id).max().unwrap_or(0))
}

async fn handle_watch_command(
    ctx: &AppContext,
    reference: &str,
    events_arg: Option<&str>,
    now: i64,
) -> Result<(), StorageError> {
    let thread_id = match parse_ref(reference) {
        Ok(id) => id,
        Err(error) => {
            reply_text(
                ctx,
                format!("Не удалось распознать тему: {}.", html_escape(&error)),
            )
            .await;
            return Ok(());
        }
    };
    let events = match parse_watch_events_or_all(events_arg) {
        Ok(events) => events,
        Err(error) => {
            reply_text(ctx, html_escape(&error.to_string())).await;
            return Ok(());
        }
    };
    let dto = match ctx.lolz.get_thread(thread_id).await {
        Ok(dto) => dto,
        Err(error) => {
            reply_thread_fetch_error(ctx, thread_id, error).await?;
            return Ok(());
        }
    };
    let info = ThreadInfo::from(&dto);
    ctx.db.upsert_thread_meta(&info, now).await?;
    let cursor_post_id = match baseline_post_id(ctx, &info).await {
        Ok(id) => id,
        Err(error) => {
            reply_text(
                ctx,
                format!(
                    "Не удалось получить стартовый пост темы: {}",
                    html_escape(&error.to_string())
                ),
            )
            .await;
            return Ok(());
        }
    };
    ctx.db
        .upsert_subscription(thread_id, events, cursor_post_id, info.last_bump_date, now)
        .await?;
    let text = format!(
        "🔔 Подписка добавлена: <b>{}</b>\nСобытия: {} · слежу с текущего состояния.",
        html_escape(&truncate_chars(&info.title, 80)),
        events.label_ru()
    );
    reply_view(
        ctx,
        RenderedView::with_keyboard(
            text,
            keyboard(vec![vec![url_button("Открыть тему", info.view_url)]]),
        ),
    )
    .await;
    Ok(())
}

async fn handle_unwatch_command(ctx: &AppContext, reference: &str) -> Result<(), StorageError> {
    let thread_id = match parse_ref(reference) {
        Ok(id) => id,
        Err(error) => {
            reply_text(
                ctx,
                format!("Не удалось распознать тему: {}.", html_escape(&error)),
            )
            .await;
            return Ok(());
        }
    };
    let removed = ctx.db.remove_subscription(thread_id).await?;
    let text = if removed {
        format!("Подписка на тему <code>{thread_id}</code> удалена.")
    } else {
        format!("Подписки на тему <code>{thread_id}</code> не было.")
    };
    reply_text(ctx, text).await;
    Ok(())
}

async fn handle_forums_command(
    ctx: &AppContext,
    action: ForumAction,
    now: i64,
) -> Result<(), StorageError> {
    match action {
        ForumAction::List => {
            let forums = ctx.db.list_forums().await?;
            reply_view(ctx, render_forums(&forums)).await;
        }
        ForumAction::Add(raw) => {
            let Ok(forum_id) = raw.parse::<i64>() else {
                reply_text(ctx, "ID раздела должен быть положительным числом.").await;
                return Ok(());
            };
            if forum_id <= 0 {
                reply_text(ctx, "ID раздела должен быть положительным числом.").await;
                return Ok(());
            }
            let forum = match ctx.lolz.get_forum(forum_id).await {
                Ok(forum) => forum,
                Err(error) => {
                    reply_text(
                        ctx,
                        format!(
                            "Не удалось получить раздел: {}",
                            html_escape(&error.to_string())
                        ),
                    )
                    .await;
                    return Ok(());
                }
            };
            let title = if forum.title.trim().is_empty() {
                format!("Раздел {forum_id}")
            } else {
                forum.title.trim().to_owned()
            };
            let added = ctx.db.add_forum(forum_id, &title, now).await?;
            let text = if added {
                format!(
                    "Раздел <b>{}</b> (<code>{forum_id}</code>) добавлен в трекер.",
                    html_escape(&title)
                )
            } else {
                format!("Раздел <code>{forum_id}</code> уже отслеживается.")
            };
            reply_text(ctx, text).await;
        }
        ForumAction::Remove(raw) => {
            let Ok(forum_id) = raw.parse::<i64>() else {
                reply_text(ctx, "ID раздела должен быть положительным числом.").await;
                return Ok(());
            };
            let removed = ctx.db.remove_forum(forum_id).await?;
            let text = if removed {
                format!("Раздел <code>{forum_id}</code> удалён из трекера.")
            } else {
                format!("Раздел <code>{forum_id}</code> не отслеживался.")
            };
            reply_text(ctx, text).await;
        }
        ForumAction::Alert { forum_id, mode } => {
            let Ok(forum_id) = forum_id.parse::<i64>() else {
                reply_text(ctx, "ID раздела должен быть положительным числом.").await;
                return Ok(());
            };
            let mode = match AlertMode::parse(&mode) {
                Ok(mode) => mode,
                Err(error) => {
                    reply_text(ctx, html_escape(&error.to_string())).await;
                    return Ok(());
                }
            };
            let updated = ctx.db.set_forum_alert_mode(forum_id, mode).await?;
            let text = if updated {
                format!(
                    "Бампы раздела <code>{forum_id}</code>: <b>{}</b>.",
                    mode.label_ru()
                )
            } else {
                format!("Раздел <code>{forum_id}</code> не отслеживается.")
            };
            reply_text(ctx, text).await;
        }
        ForumAction::New { forum_id, enabled } => {
            let Ok(forum_id) = forum_id.parse::<i64>() else {
                reply_text(ctx, "ID раздела должен быть положительным числом.").await;
                return Ok(());
            };
            let enabled = match enabled.trim().to_ascii_lowercase().as_str() {
                "on" | "1" | "true" | "вкл" => true,
                "off" | "0" | "false" | "выкл" => false,
                _ => {
                    reply_text(
                        ctx,
                        "Использование: <code>/forums new &lt;id&gt; on|off</code>",
                    )
                    .await;
                    return Ok(());
                }
            };
            let updated = ctx.db.set_forum_alert_new(forum_id, enabled).await?;
            let text = if updated {
                let label = if enabled { "вкл" } else { "выкл" };
                format!("Новые темы раздела <code>{forum_id}</code>: <b>{label}</b>.")
            } else {
                format!(
                    "Раздел <code>{forum_id}</code> не отслеживается. Сначала: <code>/forums add {forum_id}</code>"
                )
            };
            reply_text(ctx, text).await;
        }
    }
    Ok(())
}

async fn handle_bump_command(
    ctx: &AppContext,
    action: BumpAction,
    now: i64,
) -> Result<(), StorageError> {
    match action {
        BumpAction::List => {
            let views = load_bump_views(ctx).await?;
            reply_view(ctx, render_bump_list(&views, now)).await;
        }
        BumpAction::Add(reference) => {
            let thread_id = match parse_ref(&reference) {
                Ok(id) => id,
                Err(error) => {
                    reply_text(
                        ctx,
                        format!("Не удалось распознать тему: {}.", html_escape(&error)),
                    )
                    .await;
                    return Ok(());
                }
            };
            let dto = match ctx.lolz.get_thread(thread_id).await {
                Ok(dto) => dto,
                Err(error) => {
                    reply_text(
                        ctx,
                        format!(
                            "Не удалось получить тему: {}",
                            html_escape(&error.to_string())
                        ),
                    )
                    .await;
                    return Ok(());
                }
            };
            let info = ThreadInfo::from(&dto);
            ctx.db.upsert_thread_meta(&info, now).await?;
            let added = ctx.db.add_bump_thread(thread_id, now).await?;
            let state = if info.bump_can {
                "бамп доступен сейчас".to_owned()
            } else if let Some(next) = info.bump_next_available {
                format!("следующий бамп после {}", fmt_datetime_msk(Some(next)))
            } else {
                "состояние бампа пока неизвестно".to_owned()
            };
            let text = if added {
                format!(
                    "🚀 Автобамп добавлен: <b>{}</b>\n{state}.",
                    html_escape(&truncate_chars(&info.title, 80))
                )
            } else {
                format!("Тема <code>{thread_id}</code> уже в автобампе.")
            };
            reply_text(ctx, text).await;
        }
        BumpAction::Remove(reference) => {
            let thread_id = match parse_ref(&reference) {
                Ok(id) => id,
                Err(error) => {
                    reply_text(
                        ctx,
                        format!("Не удалось распознать тему: {}.", html_escape(&error)),
                    )
                    .await;
                    return Ok(());
                }
            };
            let removed = ctx.db.remove_bump_thread(thread_id).await?;
            let text = if removed {
                format!("Тема <code>{thread_id}</code> убрана из автобампа.")
            } else {
                format!("Темы <code>{thread_id}</code> не было в автобампе.")
            };
            reply_text(ctx, text).await;
        }
        BumpAction::Now(reference) => {
            let thread_id = match parse_ref(&reference) {
                Ok(id) => id,
                Err(error) => {
                    reply_text(
                        ctx,
                        format!("Не удалось распознать тему: {}.", html_escape(&error)),
                    )
                    .await;
                    return Ok(());
                }
            };
            let dto = match ctx.lolz.get_thread(thread_id).await {
                Ok(dto) => dto,
                Err(error) => {
                    reply_text(
                        ctx,
                        format!(
                            "Не удалось получить тему: {}",
                            html_escape(&error.to_string())
                        ),
                    )
                    .await;
                    return Ok(());
                }
            };
            let info = ThreadInfo::from(&dto);
            ctx.db.upsert_thread_meta(&info, now).await?;
            if is_bump_due(info.bump_can, info.bump_next_available, now) {
                reply_view(ctx, render_bump_confirm(&info)).await;
            } else {
                reply_view(ctx, render_not_due(&info)).await;
            }
        }
    }
    Ok(())
}

fn render_not_due(info: &ThreadInfo) -> RenderedView {
    let reason = if let Some(next) = info.bump_next_available {
        format!("КД до <code>{}</code>", fmt_datetime_msk(Some(next)))
    } else if let Some(error) = &info.bump_error {
        html_escape(&truncate_chars(error, 160))
    } else {
        "бамп недоступен".to_owned()
    };
    let text = format!(
        "<b>Бамп пока недоступен</b>\n<b>{}</b>\n{reason}",
        html_escape(&truncate_chars(&info.title, 80))
    );
    RenderedView::with_keyboard(text, back_keyboard())
}

fn parse_positive_id(raw: &str) -> Option<i64> {
    raw.trim().parse::<i64>().ok().filter(|value| *value > 0)
}

fn lolz_error_text(error: &LolzError, pm: bool) -> String {
    let message = error.to_string();
    if pm && matches!(error, LolzError::Forbidden { .. }) {
        format!("{message}. Для диалогов токену нужны права read, post и conversate")
    } else {
        message
    }
}

fn pm_error_view(prefix: &str, error: &LolzError) -> RenderedView {
    RenderedView::with_keyboard(
        format!("{prefix}: {}", html_escape(&lolz_error_text(error, true))),
        back_keyboard(),
    )
}

async fn reply_pm_error(ctx: &AppContext, prefix: &str, error: &LolzError) {
    reply_text(
        ctx,
        format!("{prefix}: {}", html_escape(&lolz_error_text(error, true))),
    )
    .await;
}

async fn load_conversations_list(ctx: &AppContext) -> Result<RenderedView, LolzError> {
    let conversations = ctx.lolz.list_conversations(1, PM_LIST_LIMIT).await?;
    Ok(render_conversations(&conversations))
}

async fn load_conversation_view(
    ctx: &AppContext,
    conversation_id: i64,
) -> Result<RenderedView, LolzError> {
    let conversation = ctx
        .lolz
        .get_conversation(conversation_id)
        .await?
        .ok_or(LolzError::NotFound)?;
    let mut messages = ctx
        .lolz
        .get_conversation_messages(
            conversation_id,
            1,
            PM_MESSAGE_FETCH_LIMIT,
            "natural_reverse",
        )
        .await?;
    messages.sort_by_key(|message| message.message_id);
    let start = messages.len().saturating_sub(PM_SHOW_MESSAGES);
    let recent: Vec<ConversationMessageDto> = messages.into_iter().skip(start).collect();
    Ok(render_conversation(&conversation, &recent))
}

async fn resolve_pm_recipient(ctx: &AppContext, raw: &str) -> Result<Option<UserDto>, LolzError> {
    let trimmed = raw.trim();
    if let Ok(user_id) = trimmed.parse::<i64>() {
        return Ok((user_id > 0).then(|| UserDto {
            user_id,
            username: user_id.to_string(),
        }));
    }
    let username = trimmed.strip_prefix('@').unwrap_or(trimmed);
    if username.is_empty() {
        return Ok(None);
    }
    let users = ctx.lolz.find_users(username).await?;
    Ok(users
        .into_iter()
        .find(|user| user.username.eq_ignore_ascii_case(username)))
}

async fn handle_pm_command(ctx: &AppContext, action: PmAction) -> Result<(), StorageError> {
    match action {
        PmAction::List => match load_conversations_list(ctx).await {
            Ok(view) => reply_view(ctx, view).await,
            Err(error) => reply_pm_error(ctx, "Не удалось получить диалоги", &error).await,
        },
        PmAction::Show(raw) => {
            let Some(conversation_id) = parse_positive_id(&raw) else {
                reply_text(ctx, "ID диалога должен быть положительным числом.").await;
                return Ok(());
            };
            match load_conversation_view(ctx, conversation_id).await {
                Ok(view) => reply_view(ctx, view).await,
                Err(error) => reply_pm_error(ctx, "Не удалось получить диалог", &error).await,
            }
        }
        PmAction::Read(raw) => {
            let Some(conversation_id) = parse_positive_id(&raw) else {
                reply_text(ctx, "ID диалога должен быть положительным числом.").await;
                return Ok(());
            };
            match ctx.lolz.mark_conversation_read(conversation_id).await {
                Ok(()) => {
                    reply_text(
                        ctx,
                        format!("Диалог <code>{conversation_id}</code> отмечен прочитанным."),
                    )
                    .await;
                }
                Err(error) => {
                    reply_pm_error(ctx, "Не удалось отметить диалог прочитанным", &error).await;
                }
            }
        }
        PmAction::Reply {
            conversation_id,
            text,
        } => {
            let Some(conversation_id) = parse_positive_id(&conversation_id) else {
                reply_text(ctx, "ID диалога должен быть положительным числом.").await;
                return Ok(());
            };
            if text.trim().is_empty() {
                reply_text(ctx, "Текст сообщения не должен быть пустым.").await;
                return Ok(());
            }
            match ctx
                .lolz
                .send_conversation_message(conversation_id, &text, None)
                .await
            {
                Ok(_) => {
                    let view = RenderedView::with_keyboard(
                        format!("✉️ Сообщение отправлено в диалог <code>{conversation_id}</code>."),
                        keyboard(vec![
                            vec![callback_button(
                                "Открыть диалог",
                                Callback::OpenConversation(conversation_id).encode(),
                            )],
                            vec![
                                callback_button("✉️ Диалоги", Callback::Conversations.encode()),
                                callback_button("🏠 Меню", Callback::Menu.encode()),
                            ],
                        ]),
                    );
                    reply_view(ctx, view).await;
                }
                Err(error) => {
                    reply_pm_error(ctx, "Не удалось отправить сообщение", &error).await;
                }
            }
        }
        PmAction::Start { recipient, text } => {
            if text.trim().is_empty() {
                reply_text(ctx, "Текст сообщения не должен быть пустым.").await;
                return Ok(());
            }
            let user = match resolve_pm_recipient(ctx, &recipient).await {
                Ok(Some(user)) => user,
                Ok(None) => {
                    let name = recipient.trim().trim_start_matches('@');
                    reply_text(
                        ctx,
                        format!("Пользователь <b>{}</b> не найден.", html_escape(name)),
                    )
                    .await;
                    return Ok(());
                }
                Err(error) => {
                    reply_pm_error(ctx, "Не удалось найти пользователя", &error).await;
                    return Ok(());
                }
            };
            match ctx.lolz.start_conversation(user.user_id).await {
                Ok(conversation) => {
                    match ctx
                        .lolz
                        .send_conversation_message(conversation.conversation_id, &text, None)
                        .await
                    {
                        Ok(_) => {
                            let view = RenderedView::with_keyboard(
                                format!(
                                    "✉️ Диалог с <b>{}</b> (<code>{}</code>) создан, сообщение отправлено.",
                                    html_escape(&user.username),
                                    conversation.conversation_id
                                ),
                                keyboard(vec![
                                    vec![callback_button(
                                        "Открыть диалог",
                                        Callback::OpenConversation(conversation.conversation_id)
                                            .encode(),
                                    )],
                                    vec![callback_button("🏠 Меню", Callback::Menu.encode())],
                                ]),
                            );
                            reply_view(ctx, view).await;
                        }
                        Err(error) => {
                            reply_text(
                                ctx,
                                format!(
                                    "Диалог <code>{}</code> создан, но отправить сообщение не удалось: {}",
                                    conversation.conversation_id,
                                    html_escape(&lolz_error_text(&error, true))
                                ),
                            )
                            .await;
                        }
                    }
                }
                Err(error) => {
                    reply_pm_error(ctx, "Не удалось начать диалог", &error).await;
                }
            }
        }
    }
    Ok(())
}

async fn handle_top_command(
    ctx: &AppContext,
    raw_forum: Option<&str>,
    recent: bool,
    now: i64,
) -> Result<(), StorageError> {
    let forums = ctx.db.list_forums().await?;
    if forums.is_empty() {
        reply_text(
            ctx,
            "Разделы не отслеживаются: <code>/forums add &lt;id&gt;</code>",
        )
        .await;
        return Ok(());
    }
    let forum_id = match raw_forum {
        Some(raw) => match raw.parse::<i64>() {
            Ok(id) if forums.iter().any(|forum| forum.forum_id == id) => id,
            _ => {
                reply_text(ctx, "Этот раздел не отслеживается. Список: /forums").await;
                return Ok(());
            }
        },
        None => forums.first().map(|forum| forum.forum_id).unwrap_or(0),
    };
    if recent {
        let rows = ctx.db.recent_bumps(forum_id, 10).await?;
        reply_view(ctx, render_recent_bumps(forum_id, &forums, &rows)).await;
    } else {
        let rows = ctx
            .db
            .top_bumpers(forum_id, now.saturating_sub(7 * 86_400), 12)
            .await?;
        reply_view(ctx, render_top(forum_id, &forums, &rows, 7)).await;
    }
    Ok(())
}

async fn handle_settings_command(
    ctx: &AppContext,
    action: SettingsAction,
    now: i64,
) -> Result<(), StorageError> {
    match action {
        SettingsAction::Show => {
            let settings = ctx.db.runtime_settings().await?;
            reply_view(ctx, render_settings(&settings)).await;
        }
        SettingsAction::Set { key, value } => {
            match ctx.db.set_setting_validated(&key, &value, now).await {
                Ok(normalized) => {
                    let settings = ctx.db.runtime_settings().await?;
                    let text = format!(
                        "Сохранено: <code>{}</code> = <b>{}</b>\n\n{}",
                        html_escape(&key),
                        html_escape(&normalized),
                        render_settings(&settings).text
                    );
                    reply_view(
                        ctx,
                        RenderedView::with_keyboard(
                            text,
                            keyboard(vec![vec![callback_button(
                                "🏠 Меню",
                                Callback::Menu.encode(),
                            )]]),
                        ),
                    )
                    .await;
                }
                Err(error) => {
                    reply_text(
                        ctx,
                        format!("Не удалось сохранить: {}", html_escape(&error.to_string())),
                    )
                    .await;
                }
            }
        }
    }
    Ok(())
}

fn callback_target(query: &CallbackQuery) -> Option<(i64, i32)> {
    match query.message.as_ref()? {
        MaybeInaccessibleMessage::Message(message) => Some((message.chat.id, message.message_id)),
        MaybeInaccessibleMessage::InaccessibleMessage(message) => {
            Some((message.chat.id, message.message_id))
        }
    }
}

async fn handle_callback(ctx: &AppContext, query: &CallbackQuery) {
    if !is_admin_user(query.from.id, ctx.admin_id) {
        let _ = ctx
            .tg
            .answer_callback_query(&query.id, Some("Нет доступа"))
            .await;
        return;
    }
    if let Err(error) = ctx.tg.answer_callback_query(&query.id, None).await {
        tracing::warn!(%error, "failed to answer callback query");
    }
    let target = callback_target(query);
    if target.is_some_and(|(chat_id, _)| chat_id != ctx.admin_id) {
        return;
    }
    let Some(data) = query.data.as_deref() else {
        return;
    };
    let callback = match Callback::parse(data) {
        Ok(callback) => callback,
        Err(_) => {
            show_view(
                ctx,
                target,
                RenderedView::with_keyboard("Неизвестное действие.", back_keyboard()),
            )
            .await;
            return;
        }
    };
    if let Err(error) = dispatch_callback(ctx, callback, target).await {
        tracing::warn!(%error, "callback handler failed");
        show_view(
            ctx,
            target,
            RenderedView::with_keyboard(
                "Внутренняя ошибка базы данных. Подробности в логах.",
                back_keyboard(),
            ),
        )
        .await;
    }
}

async fn dispatch_callback(
    ctx: &AppContext,
    callback: Callback,
    target: Option<(i64, i32)>,
) -> Result<(), StorageError> {
    let now = now_epoch();
    match callback {
        Callback::Menu => {
            let data = load_menu_data(ctx).await?;
            show_view(ctx, target, render_menu(&data, now)).await;
        }
        Callback::Positions => {
            let data = load_menu_data(ctx).await?;
            show_view(ctx, target, render_positions(&data, now)).await;
        }
        Callback::Top(forum_id) => {
            let forums = ctx.db.list_forums().await?;
            if forums.iter().any(|forum| forum.forum_id == forum_id) {
                let rows = ctx
                    .db
                    .top_bumpers(forum_id, now.saturating_sub(7 * 86_400), 12)
                    .await?;
                show_view(ctx, target, render_top(forum_id, &forums, &rows, 7)).await;
            } else {
                show_view(
                    ctx,
                    target,
                    RenderedView::with_keyboard("Раздел не отслеживается.", back_keyboard()),
                )
                .await;
            }
        }
        Callback::RecentBumps(forum_id) => {
            let forums = ctx.db.list_forums().await?;
            if forums.iter().any(|forum| forum.forum_id == forum_id) {
                let rows = ctx.db.recent_bumps(forum_id, 10).await?;
                show_view(ctx, target, render_recent_bumps(forum_id, &forums, &rows)).await;
            } else {
                show_view(
                    ctx,
                    target,
                    RenderedView::with_keyboard("Раздел не отслеживается.", back_keyboard()),
                )
                .await;
            }
        }
        Callback::Subscriptions => {
            let views = load_subscription_views(ctx).await?;
            show_view(ctx, target, render_subscriptions(&views)).await;
        }
        Callback::ToggleWatch(thread_id) => {
            if ctx.db.get_subscription(thread_id).await?.is_some() {
                ctx.db.remove_subscription(thread_id).await?;
            } else {
                match ctx.lolz.get_thread(thread_id).await {
                    Ok(dto) => {
                        let info = ThreadInfo::from(&dto);
                        ctx.db.upsert_thread_meta(&info, now).await?;
                        let cursor_post_id = match baseline_post_id(ctx, &info).await {
                            Ok(id) => id,
                            Err(error) => {
                                show_view(
                                    ctx,
                                    target,
                                    RenderedView::with_keyboard(
                                        format!(
                                            "Не удалось получить стартовый пост темы: {}",
                                            html_escape(&error.to_string())
                                        ),
                                        back_keyboard(),
                                    ),
                                )
                                .await;
                                return Ok(());
                            }
                        };
                        ctx.db
                            .upsert_subscription(
                                thread_id,
                                WatchEvents::ALL,
                                cursor_post_id,
                                info.last_bump_date,
                                now,
                            )
                            .await?;
                    }
                    Err(error) => {
                        show_view(
                            ctx,
                            target,
                            RenderedView::with_keyboard(
                                format!(
                                    "Не удалось подписаться: {}",
                                    html_escape(&error.to_string())
                                ),
                                back_keyboard(),
                            ),
                        )
                        .await;
                        return Ok(());
                    }
                }
            }
            let views = load_subscription_views(ctx).await?;
            show_view(ctx, target, render_subscriptions(&views)).await;
        }
        Callback::Forums => {
            let forums = ctx.db.list_forums().await?;
            show_view(ctx, target, render_forums(&forums)).await;
        }
        Callback::CycleForumAlert(forum_id) => {
            if let Some(forum) = ctx.db.get_forum(forum_id).await? {
                let next = forum.mode().map(AlertMode::next).unwrap_or(AlertMode::Off);
                ctx.db.set_forum_alert_mode(forum_id, next).await?;
            }
            let forums = ctx.db.list_forums().await?;
            show_view(ctx, target, render_forums(&forums)).await;
        }
        Callback::ToggleForumNew(forum_id) => {
            if let Some(forum) = ctx.db.get_forum(forum_id).await? {
                ctx.db
                    .set_forum_alert_new(forum_id, !forum.watches_new())
                    .await?;
            }
            let forums = ctx.db.list_forums().await?;
            show_view(ctx, target, render_forums(&forums)).await;
        }
        Callback::RemoveForum(forum_id) => {
            ctx.db.remove_forum(forum_id).await?;
            let forums = ctx.db.list_forums().await?;
            show_view(ctx, target, render_forums(&forums)).await;
        }
        Callback::Settings => {
            let settings = ctx.db.runtime_settings().await?;
            show_view(ctx, target, render_settings(&settings)).await;
        }
        Callback::Status => {
            let data = load_status_data(ctx).await?;
            show_view(ctx, target, render_status(&data)).await;
        }
        Callback::TogglePause => {
            let settings = ctx.db.runtime_settings().await?;
            ctx.db.set_paused(!settings.paused, now).await?;
            let data = load_menu_data(ctx).await?;
            show_view(ctx, target, render_menu(&data, now)).await;
        }
        Callback::BumpList => {
            let views = load_bump_views(ctx).await?;
            show_view(ctx, target, render_bump_list(&views, now)).await;
        }
        Callback::BumpConfirm(thread_id) => match ctx.lolz.get_thread(thread_id).await {
            Ok(dto) => {
                let info = ThreadInfo::from(&dto);
                ctx.db.upsert_thread_meta(&info, now).await?;
                if is_bump_due(info.bump_can, info.bump_next_available, now) {
                    show_view(ctx, target, render_bump_confirm(&info)).await;
                } else {
                    show_view(ctx, target, render_not_due(&info)).await;
                }
            }
            Err(error) => {
                show_view(
                    ctx,
                    target,
                    RenderedView::with_keyboard(
                        format!(
                            "Не удалось получить тему: {}",
                            html_escape(&error.to_string())
                        ),
                        back_keyboard(),
                    ),
                )
                .await;
            }
        },
        Callback::BumpNow(thread_id) => {
            let view = match manual_bump(ctx, thread_id).await {
                Ok(ManualBumpOutcome::Bumped { .. }) => RenderedView::with_keyboard(
                    "✅ <b>Бамп выполнен</b>\nДетали придут следующим уведомлением.",
                    back_keyboard(),
                ),
                Ok(ManualBumpOutcome::NotDue { info }) => render_not_due(&info),
                Err(error) => RenderedView::with_keyboard(
                    format!("❌ Ошибка бампа: {}", html_escape(&error.to_string())),
                    back_keyboard(),
                ),
            };
            show_view(ctx, target, view).await;
        }
        Callback::RemoveBumpThread(thread_id) => {
            ctx.db.remove_bump_thread(thread_id).await?;
            let views = load_bump_views(ctx).await?;
            show_view(ctx, target, render_bump_list(&views, now)).await;
        }
        Callback::Conversations => match load_conversations_list(ctx).await {
            Ok(view) => show_view(ctx, target, view).await,
            Err(error) => {
                show_view(
                    ctx,
                    target,
                    pm_error_view("Не удалось получить диалоги", &error),
                )
                .await;
            }
        },
        Callback::OpenConversation(conversation_id) => {
            match load_conversation_view(ctx, conversation_id).await {
                Ok(view) => show_view(ctx, target, view).await,
                Err(error) => {
                    show_view(
                        ctx,
                        target,
                        pm_error_view("Не удалось получить диалог", &error),
                    )
                    .await;
                }
            }
        }
        Callback::MarkConversationRead(conversation_id) => {
            match ctx.lolz.mark_conversation_read(conversation_id).await {
                Ok(()) => match load_conversation_view(ctx, conversation_id).await {
                    Ok(view) => show_view(ctx, target, view).await,
                    Err(error) => {
                        show_view(
                            ctx,
                            target,
                            pm_error_view("Не удалось получить диалог", &error),
                        )
                        .await;
                    }
                },
                Err(error) => {
                    show_view(
                        ctx,
                        target,
                        pm_error_view("Не удалось отметить диалог прочитанным", &error),
                    )
                    .await;
                }
            }
        }
    }
    Ok(())
}
