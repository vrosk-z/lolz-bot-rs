//! Telegram update router: commands, callbacks, i18n, and owner authorization.

use std::sync::Arc;

use frankenstein::types::{CallbackQuery, MaybeInaccessibleMessage, Message};
use frankenstein::updates::{Update, UpdateContent};
use tokio_util::sync::CancellationToken;

use crate::app::AppError;
use crate::bot::commands::{parse_command, BumpAction, Command, ForumAction, SettingsAction};
use crate::context::AppContext;
use crate::domain::bump::is_bump_due;
use crate::domain::callback::{Callback, DialogueTarget};
use crate::domain::i18n::Lang;
use crate::domain::settings::{
    parse_watch_events_or_all, AlertMode, DEFAULT_UTC_OFFSET_MIN, KEY_BUMP_POLL_INTERVAL, KEY_LANG,
    KEY_QUIET_HOURS, KEY_SUB_POLL_INTERVAL, KEY_TRACK_INTERVAL, KEY_TRACK_PAGES, KEY_UTC_OFFSET,
};
use crate::domain::subscription::WatchEvents;
use crate::domain::text::{html_escape, truncate_chars};
use crate::domain::thread::ThreadInfo;
use crate::domain::thread_ref::{parse_thread_ref, ThreadRefError};
use crate::jobs::bumper::{manual_bump, ManualBumpOutcome};
use crate::presentation::time::fmt_datetime;
use crate::presentation::views::{
    render_bump_add_prompt, render_bump_confirm, render_bump_hub, render_bump_thread_detail,
    render_bump_threads_list, render_event, render_forum_add_prompt, render_forum_detail,
    render_forum_list, render_forums, render_help_view, render_menu, render_onboarding,
    render_recent_bumps, render_remove_bump_confirm, render_remove_forum_confirm,
    render_setting_prompt, render_settings, render_status, render_subscription_add_prompt,
    render_subscription_detail, render_subscription_list, render_subscriptions, render_thread_card,
    render_timezone_picker, render_token_help, render_token_memo, render_top,
    render_unwatch_confirm, BumpThreadView, MenuData, RenderedView, StatusData, SubscriptionView,
    ThreadCard,
};
use crate::storage::state::{
    STATE_DIALOGUE, STATE_LAST_BUMP_ERROR, STATE_LAST_NOTIFY_ERROR, STATE_LAST_POLL_AT,
    STATE_LAST_POLL_ERROR, STATE_LAST_TRACK_AT, STATE_LAST_TRACK_ERROR, STATE_TG_OFFSET,
};
use crate::storage::{now_epoch, StorageError};
use crate::telegram::markup::{callback_button, keyboard, url_button};
use crate::telegram::TelegramError;

const POLL_TIMEOUT_SECS: u32 = 25;
const DIALOGUE_BUMP_ADD: &str = "bump_add";
const DIALOGUE_FORUM_ADD: &str = "forum_add";
const DIALOGUE_SUB_ADD: &str = "sub_add";
const DIALOGUE_SETTING_PREFIX: &str = "setting:";
const RECENT_BUMP_DEDUP_SEC: i64 = 30;

fn rate_limit_delay(retry_after: Option<u32>, backoff_secs: u64) -> u64 {
    retry_after.map_or(backoff_secs, |secs| u64::from(secs.max(1)))
}

/// Run the Telegram long-polling loop until cancelled or the bot stops.
pub async fn run_bot(ctx: Arc<AppContext>, cancel: CancellationToken) -> Result<(), AppError> {
    ctx.tg.delete_webhook().await?;
    let me = ctx.tg.get_me().await?;
    tracing::info!(username = %me.username.unwrap_or_default(), "telegram bot connected");
    let commands_ru = vec![
        ("menu".to_owned(), "Панель управления".to_owned()),
        ("thread".to_owned(), "Карточка темы".to_owned()),
        ("watch".to_owned(), "Подписка на тему".to_owned()),
        ("unwatch".to_owned(), "Отписаться от темы".to_owned()),
        ("subs".to_owned(), "Мои подписки".to_owned()),
        ("forums".to_owned(), "Разделы и алерты".to_owned()),
        ("bump".to_owned(), "Автобамп тем".to_owned()),
        ("top".to_owned(), "Топ бамперов".to_owned()),
        ("bumps".to_owned(), "Последние бампы".to_owned()),
        ("settings".to_owned(), "Настройки".to_owned()),
        ("lang".to_owned(), "Язык интерфейса".to_owned()),
        ("status".to_owned(), "Статус".to_owned()),
    ];
    let commands_en = vec![
        ("menu".to_owned(), "Control panel".to_owned()),
        ("thread".to_owned(), "Thread card".to_owned()),
        ("watch".to_owned(), "Watch a thread".to_owned()),
        ("unwatch".to_owned(), "Unwatch a thread".to_owned()),
        ("subs".to_owned(), "Subscriptions".to_owned()),
        ("forums".to_owned(), "Forums and alerts".to_owned()),
        ("bump".to_owned(), "Auto-bump threads".to_owned()),
        ("top".to_owned(), "Top bumpers".to_owned()),
        ("bumps".to_owned(), "Recent bumps".to_owned()),
        ("settings".to_owned(), "Settings".to_owned()),
        ("lang".to_owned(), "Interface language".to_owned()),
        ("status".to_owned(), "Status".to_owned()),
    ];
    if let Err(error) = ctx.tg.set_my_commands(&commands_en, None).await {
        tracing::warn!(%error, "failed to register default telegram commands");
    }
    if let Err(error) = ctx.tg.set_my_commands(&commands_ru, Some("ru")).await {
        tracing::warn!(%error, "failed to register ru telegram commands");
    }
    if let Err(error) = ctx.tg.set_my_commands(&commands_en, Some("en")).await {
        tracing::warn!(%error, "failed to register en telegram commands");
    }

    let mut offset = ctx.db.get_state_i64(STATE_TG_OFFSET).await?;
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
                return Err(AppError::Telegram(TelegramError::Unauthorized));
            }
            Err(TelegramError::Conflict) => {
                tracing::error!("another process is polling this bot token");
                return Err(AppError::Telegram(TelegramError::Conflict));
            }
            Err(TelegramError::RateLimited { retry_after }) => {
                let delay = rate_limit_delay(retry_after, backoff_secs);
                tracing::warn!(delay, "telegram rate limited polling");
                if !crate::jobs::cancellable_sleep(&cancel, delay).await {
                    return Ok(());
                }
                if retry_after.is_none() {
                    backoff_secs = backoff_secs.saturating_mul(2).min(3600);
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
        .is_some_and(|user| !user.is_bot && is_admin_user(user.id, admin_id));
    from_ok && message.chat.id == admin_id
}

async fn current_lang(ctx: &AppContext) -> Lang {
    ctx.db
        .runtime_settings()
        .await
        .map(|settings| settings.lang)
        .unwrap_or(Lang::Ru)
}

async fn current_offset(ctx: &AppContext) -> i64 {
    ctx.db
        .runtime_settings()
        .await
        .map(|settings| settings.utc_offset_min)
        .unwrap_or(DEFAULT_UTC_OFFSET_MIN)
}

async fn handle_message(ctx: &AppContext, message: &Message) {
    if !message_authorized(message, ctx.admin_id) {
        tracing::warn!("ignored message from unauthorized chat or user");
        return;
    }
    let Some(raw_text) = message.text.as_deref() else {
        return;
    };
    let text = raw_text.trim();
    if text.is_empty() {
        return;
    }
    let lang = current_lang(ctx).await;
    match ctx.db.get_state(STATE_DIALOGUE).await {
        Ok(Some(dialogue)) => {
            if !text.starts_with('/') {
                let now = now_epoch();
                if dialogue == DIALOGUE_BUMP_ADD {
                    handle_bump_add_input(ctx, text, now, lang).await;
                    return;
                }
                if dialogue == DIALOGUE_FORUM_ADD {
                    handle_forum_add_input(ctx, text, now, lang).await;
                    return;
                }
                if dialogue == DIALOGUE_SUB_ADD {
                    handle_subscription_add_input(ctx, text, now, lang).await;
                    return;
                }
                if let Some(key) = dialogue.strip_prefix(DIALOGUE_SETTING_PREFIX) {
                    handle_setting_input(ctx, key, text, now, lang).await;
                    return;
                }
            } else if let Err(error) = ctx.db.clear_state(STATE_DIALOGUE).await {
                tracing::warn!(%error, "failed to clear dialogue state");
            }
        }
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(%error, "failed to read dialogue state");
        }
    }
    if !text.starts_with('/') {
        reply_view(
            ctx,
            RenderedView::with_keyboard(
                lang.pick("Не понял сообщение.", "Unknown message."),
                keyboard(vec![vec![callback_button(
                    lang.pick("Меню", "Menu"),
                    Callback::Menu.encode(),
                )]]),
            ),
        )
        .await;
        return;
    }
    let Some(command) = parse_command(text) else {
        return;
    };
    if let Err(error) = dispatch_command(ctx, command, lang).await {
        tracing::warn!(%error, "command handler failed");
        reply_text(
            ctx,
            lang.pick(
                "Внутренняя ошибка базы данных. Подробности в логах.",
                "Internal database error. Check logs.",
            ),
        )
        .await;
    }
}

async fn dispatch_command(
    ctx: &AppContext,
    command: Command,
    lang: Lang,
) -> Result<(), StorageError> {
    let now = now_epoch();
    let offset_min = ctx.db.runtime_settings().await?.utc_offset_min;
    match command {
        Command::Start => {
            if ctx.db.get_setting(KEY_LANG).await?.is_none() {
                reply_view(ctx, render_onboarding()).await;
            } else {
                let data = load_menu_data(ctx).await?;
                reply_view(ctx, render_menu(&data, now)).await;
            }
        }
        Command::Menu => {
            let data = load_menu_data(ctx).await?;
            reply_view(ctx, render_menu(&data, now)).await;
        }
        Command::Help => {
            reply_view(ctx, render_help_view(lang)).await;
        }
        Command::Status => {
            let data = load_status_data(ctx).await?;
            reply_view(ctx, render_status(&data)).await;
        }
        Command::Pause => {
            ctx.db.set_paused(true, now).await?;
            reply_text(
                ctx,
                lang.pick(
                    "Уведомления поставлены на паузу. Возобновить можно в меню.",
                    "Notifications paused. Resume from the menu.",
                ),
            )
            .await;
        }
        Command::Resume => {
            ctx.db.set_paused(false, now).await?;
            reply_text(
                ctx,
                lang.pick("Уведомления возобновлены.", "Notifications resumed."),
            )
            .await;
        }
        Command::Lang(raw) => match raw {
            None => {
                ctx.db.set_lang(lang.toggle(), now).await?;
                let data = load_menu_data(ctx).await?;
                reply_view(ctx, render_menu(&data, now)).await;
            }
            Some(value) => match Lang::parse(&value) {
                Ok(selected) => {
                    ctx.db.set_lang(selected, now).await?;
                    let data = load_menu_data(ctx).await?;
                    reply_view(ctx, render_menu(&data, now)).await;
                }
                Err(_) => {
                    reply_text(ctx, "<code>/lang [ru|en]</code>").await;
                }
            },
        },
        Command::Subs => {
            let views = load_subscription_views(ctx).await?;
            reply_view(ctx, render_subscriptions(&views, lang)).await;
        }
        Command::Thread(reference) => {
            handle_thread_command(ctx, &reference, now, lang, offset_min).await?;
        }
        Command::Watch { reference, events } => {
            handle_watch_command(ctx, &reference, events.as_deref(), now, lang).await?;
        }
        Command::Unwatch(reference) => handle_unwatch_command(ctx, &reference, lang).await?,
        Command::Forums(action) => handle_forums_command(ctx, action, now, lang).await?,
        Command::Bump(action) => handle_bump_command(ctx, action, now, lang, offset_min).await?,
        Command::Top(forum) => {
            handle_top_command(ctx, forum.as_deref(), false, now, lang, offset_min).await?;
        }
        Command::Bumps(forum) => {
            handle_top_command(ctx, forum.as_deref(), true, now, lang, offset_min).await?;
        }
        Command::Settings(action) => handle_settings_command(ctx, action, now, lang).await?,
        Command::Invalid(usage) => {
            reply_text(
                ctx,
                format!(
                    "{}: <code>{}</code>",
                    lang.pick("Использование", "Usage"),
                    html_escape(usage)
                ),
            )
            .await;
        }
        Command::Unknown(name) => {
            reply_text(
                ctx,
                format!(
                    "{} <code>/{}</code>. {}: /help",
                    lang.pick("Неизвестная команда", "Unknown command"),
                    html_escape(&name),
                    lang.pick("Справка", "Help"),
                ),
            )
            .await;
        }
    }
    Ok(())
}

fn parse_ref(raw: &str, lang: Lang) -> Result<i64, String> {
    parse_thread_ref(raw)
        .map(|id| id.get())
        .map_err(|error| match error {
            ThreadRefError::Empty => lang.pick("пустая ссылка", "empty reference").to_owned(),
            ThreadRefError::InvalidUrl => lang
                .pick(
                    "это не ссылка на тему и не числовой ID",
                    "not a thread URL or numeric ID",
                )
                .to_owned(),
            ThreadRefError::UnsupportedHost => lang
                .pick(
                    "ссылка должна вести на lolz.team, lolz.live или lolz.guru",
                    "URL host must be lolz.team, lolz.live, or lolz.guru",
                )
                .to_owned(),
            ThreadRefError::InvalidPath => lang
                .pick(
                    "в ссылке нет пути /threads/<id>",
                    "URL path must contain /threads/<id>",
                )
                .to_owned(),
            ThreadRefError::InvalidId => lang
                .pick(
                    "ID темы должен быть положительным числом",
                    "thread ID must be a positive integer",
                )
                .to_owned(),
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

fn with_input_error(mut view: RenderedView, error: &str, lang: Lang) -> RenderedView {
    view.text.push_str(&format!(
        "<p>{}: <code>{}</code></p>",
        lang.pick("Ошибка", "Error"),
        html_escape(error)
    ));
    view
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

fn back_keyboard(lang: Lang) -> frankenstein::types::InlineKeyboardMarkup {
    keyboard(vec![vec![callback_button(
        lang.pick("Меню", "Menu"),
        Callback::Menu.encode(),
    )]])
}

async fn load_menu_data(ctx: &AppContext) -> Result<MenuData, StorageError> {
    let settings = ctx.db.runtime_settings().await?;
    let subscriptions = ctx.db.list_subscriptions().await?.len();
    let forums = ctx.db.list_forums().await?.len();
    let bump_threads = load_bump_views(ctx).await?;
    Ok(MenuData {
        paused: settings.paused,
        lang: settings.lang,
        subscriptions,
        forums,
        bump_threads,
    })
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
    let clean = |value: Option<String>| value.filter(|text| !text.trim().is_empty());
    let last_poll_error = clean(ctx.db.get_state(STATE_LAST_POLL_ERROR).await?);
    let last_track_error = clean(ctx.db.get_state(STATE_LAST_TRACK_ERROR).await?);
    let last_bump_error = clean(ctx.db.get_state(STATE_LAST_BUMP_ERROR).await?);
    let last_notify_error = clean(ctx.db.get_state(STATE_LAST_NOTIFY_ERROR).await?);
    Ok(StatusData {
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
        last_notify_error,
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

async fn load_subscription_view(
    ctx: &AppContext,
    thread_id: i64,
) -> Result<Option<SubscriptionView>, StorageError> {
    let Some(subscription) = ctx.db.get_subscription(thread_id).await? else {
        return Ok(None);
    };
    let record = ctx.db.get_thread(thread_id).await?;
    let (title, view_url) = record
        .map(|row| (row.title, row.view_url))
        .unwrap_or_default();
    Ok(Some(SubscriptionView {
        subscription,
        title,
        view_url,
    }))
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

async fn load_bump_view(
    ctx: &AppContext,
    thread_id: i64,
) -> Result<Option<BumpThreadView>, StorageError> {
    let Some(row) = ctx.db.get_bump_thread(thread_id).await? else {
        return Ok(None);
    };
    let record = ctx.db.get_thread(thread_id).await?;
    Ok(Some(BumpThreadView::from_parts(&row, record.as_ref())))
}

async fn handle_bump_add_input(ctx: &AppContext, text: &str, now: i64, lang: Lang) {
    let prompt = || render_bump_add_prompt(lang);
    let thread_id = match parse_ref(text, lang) {
        Ok(id) => id,
        Err(error) => {
            reply_view(ctx, with_input_error(prompt(), &error, lang)).await;
            return;
        }
    };
    let dto = match ctx.lolz.get_thread(thread_id).await {
        Ok(dto) => dto,
        Err(error) => {
            let message = format!(
                "{}: {error}",
                lang.pick("Не удалось получить тему", "Failed to fetch thread")
            );
            reply_view(ctx, with_input_error(prompt(), &message, lang)).await;
            return;
        }
    };
    let info = ThreadInfo::from(&dto);
    if let Err(error) = ctx.db.upsert_thread_meta(&info, now).await {
        tracing::warn!(%error, "failed to cache thread metadata");
        reply_view(
            ctx,
            with_input_error(
                prompt(),
                lang.pick(
                    "Внутренняя ошибка базы данных. Подробности в логах.",
                    "Internal database error. Check logs.",
                ),
                lang,
            ),
        )
        .await;
        return;
    }
    if let Err(error) = ctx.db.add_bump_thread(thread_id, now).await {
        tracing::warn!(%error, "failed to add auto-bump thread");
        reply_view(
            ctx,
            with_input_error(
                prompt(),
                lang.pick(
                    "Внутренняя ошибка базы данных. Подробности в логах.",
                    "Internal database error. Check logs.",
                ),
                lang,
            ),
        )
        .await;
        return;
    }
    if let Err(error) = ctx.db.clear_state(STATE_DIALOGUE).await {
        tracing::warn!(%error, "failed to clear dialogue state");
    }
    match load_bump_view(ctx, thread_id).await {
        Ok(Some(view)) => {
            let offset_min = current_offset(ctx).await;
            reply_view(ctx, render_bump_thread_detail(&view, now, lang, offset_min)).await;
        }
        Ok(None) => {
            reply_text(
                ctx,
                lang.pick(
                    "Тема добавлена, но карточка недоступна.",
                    "Thread added, but its card is unavailable.",
                ),
            )
            .await;
        }
        Err(error) => {
            tracing::warn!(%error, "failed to load bump thread view");
            reply_text(
                ctx,
                lang.pick(
                    "Внутренняя ошибка базы данных. Подробности в логах.",
                    "Internal database error. Check logs.",
                ),
            )
            .await;
        }
    }
}

async fn handle_forum_add_input(ctx: &AppContext, text: &str, now: i64, lang: Lang) {
    let prompt = || render_forum_add_prompt(lang);
    let parsed = text.trim().parse::<i64>();
    let forum_id = match parsed {
        Ok(id) if id > 0 => id,
        _ => {
            reply_view(
                ctx,
                with_input_error(
                    prompt(),
                    lang.pick(
                        "ID раздела должен быть положительным числом.",
                        "Forum ID must be a positive integer.",
                    ),
                    lang,
                ),
            )
            .await;
            return;
        }
    };
    let forum = match ctx.lolz.get_forum(forum_id).await {
        Ok(forum) => forum,
        Err(error) => {
            let message = format!(
                "{}: {error}",
                lang.pick("Не удалось получить раздел", "Failed to fetch forum")
            );
            reply_view(ctx, with_input_error(prompt(), &message, lang)).await;
            return;
        }
    };
    let title = if forum.title.trim().is_empty() {
        format!("{} {forum_id}", lang.pick("Раздел", "Forum"))
    } else {
        forum.title.trim().to_owned()
    };
    if let Err(error) = ctx.db.add_forum(forum_id, &title, now).await {
        tracing::warn!(%error, "failed to add tracked forum");
        reply_view(
            ctx,
            with_input_error(
                prompt(),
                lang.pick(
                    "Внутренняя ошибка базы данных. Подробности в логах.",
                    "Internal database error. Check logs.",
                ),
                lang,
            ),
        )
        .await;
        return;
    }
    if let Err(error) = ctx.db.clear_state(STATE_DIALOGUE).await {
        tracing::warn!(%error, "failed to clear dialogue state");
    }
    match ctx.db.get_forum(forum_id).await {
        Ok(Some(forum)) => reply_view(ctx, render_forum_detail(&forum, lang)).await,
        Ok(None) => {
            let forums = ctx.db.list_forums().await.unwrap_or_default();
            reply_view(ctx, render_forum_list(&forums, lang)).await;
        }
        Err(error) => {
            tracing::warn!(%error, "failed to load forum after add");
            reply_text(
                ctx,
                lang.pick(
                    "Внутренняя ошибка базы данных. Подробности в логах.",
                    "Internal database error. Check logs.",
                ),
            )
            .await;
        }
    }
}

async fn handle_subscription_add_input(ctx: &AppContext, text: &str, now: i64, lang: Lang) {
    let prompt = || render_subscription_add_prompt(lang);
    let thread_id = match parse_ref(text, lang) {
        Ok(id) => id,
        Err(error) => {
            reply_view(ctx, with_input_error(prompt(), &error, lang)).await;
            return;
        }
    };
    let dto = match ctx.lolz.get_thread(thread_id).await {
        Ok(dto) => dto,
        Err(error) => {
            let message = format!(
                "{}: {error}",
                lang.pick("Не удалось получить тему", "Failed to fetch thread")
            );
            reply_view(ctx, with_input_error(prompt(), &message, lang)).await;
            return;
        }
    };
    let info = ThreadInfo::from(&dto);
    if let Err(error) = ctx.db.upsert_thread_meta(&info, now).await {
        tracing::warn!(%error, "failed to cache thread metadata");
        reply_view(
            ctx,
            with_input_error(
                prompt(),
                lang.pick(
                    "Внутренняя ошибка базы данных. Подробности в логах.",
                    "Internal database error. Check logs.",
                ),
                lang,
            ),
        )
        .await;
        return;
    }
    let cursor_post_id = match baseline_post_id(ctx, &info).await {
        Ok(id) => id,
        Err(error) => {
            let message = format!(
                "{}: {error}",
                lang.pick(
                    "Не удалось получить стартовый пост темы",
                    "Failed to fetch thread baseline post"
                )
            );
            reply_view(ctx, with_input_error(prompt(), &message, lang)).await;
            return;
        }
    };
    if let Err(error) = ctx
        .db
        .upsert_subscription(
            thread_id,
            WatchEvents::ALL,
            cursor_post_id,
            info.last_bump_date,
            now,
        )
        .await
    {
        tracing::warn!(%error, "failed to add subscription");
        reply_view(
            ctx,
            with_input_error(
                prompt(),
                lang.pick(
                    "Внутренняя ошибка базы данных. Подробности в логах.",
                    "Internal database error. Check logs.",
                ),
                lang,
            ),
        )
        .await;
        return;
    }
    if let Err(error) = ctx.db.clear_state(STATE_DIALOGUE).await {
        tracing::warn!(%error, "failed to clear dialogue state");
    }
    match load_subscription_view(ctx, thread_id).await {
        Ok(Some(view)) => {
            let offset_min = current_offset(ctx).await;
            reply_view(ctx, render_subscription_detail(&view, offset_min, lang)).await;
        }
        Ok(None) => {
            let views = load_subscription_views(ctx).await.unwrap_or_default();
            reply_view(ctx, render_subscription_list(&views, lang)).await;
        }
        Err(error) => {
            tracing::warn!(%error, "failed to load subscription after add");
            reply_text(
                ctx,
                lang.pick(
                    "Внутренняя ошибка базы данных. Подробности в логах.",
                    "Internal database error. Check logs.",
                ),
            )
            .await;
        }
    }
}

async fn handle_setting_input(ctx: &AppContext, key: &str, text: &str, now: i64, lang: Lang) {
    match ctx.db.set_setting_validated(key, text, now).await {
        Ok(_) => {
            if let Err(error) = ctx.db.clear_state(STATE_DIALOGUE).await {
                tracing::warn!(%error, "failed to clear dialogue state");
            }
            match ctx.db.runtime_settings().await {
                Ok(settings) => reply_view(ctx, render_settings(&settings)).await,
                Err(error) => {
                    tracing::warn!(%error, "failed to reload settings");
                    reply_text(
                        ctx,
                        lang.pick(
                            "Внутренняя ошибка базы данных. Подробности в логах.",
                            "Internal database error. Check logs.",
                        ),
                    )
                    .await;
                }
            }
        }
        Err(error) => {
            let settings = ctx
                .db
                .runtime_settings()
                .await
                .unwrap_or_else(|_| crate::storage::settings::RuntimeSettings::default());
            let message = match &error {
                crate::storage::settings::SettingUpdateError::Value(value) => {
                    value.message(lang).to_owned()
                }
                crate::storage::settings::SettingUpdateError::Storage(_) => lang
                    .pick(
                        "Внутренняя ошибка базы данных. Подробности в логах.",
                        "Internal database error. Check logs.",
                    )
                    .to_owned(),
            };
            reply_view(
                ctx,
                render_setting_prompt(key, &settings, Some(&message), lang),
            )
            .await;
        }
    }
}

async fn reply_thread_fetch_error(
    ctx: &AppContext,
    thread_id: i64,
    error: crate::lolz::LolzError,
    lang: Lang,
) -> Result<(), StorageError> {
    if matches!(error, crate::lolz::LolzError::NotFound) {
        let forum_title = match ctx.db.get_forum(thread_id).await? {
            Some(forum) => Some(forum.title),
            None => ctx.lolz.get_forum(thread_id).await.ok().map(|f| f.title),
        };
        if let Some(title) = forum_title {
            let label = if title.trim().is_empty() {
                format!("{} {thread_id}", lang.pick("раздел", "forum"))
            } else {
                title.trim().to_owned()
            };
            let msg = match lang {
                Lang::Ru => format!(
                    "<code>{thread_id}</code> это ID раздела (<b>{}</b>), а не темы. Настройка алертов: /forums.",
                    html_escape(&label)
                ),
                Lang::En => format!(
                    "<code>{thread_id}</code> is a forum ID (<b>{}</b>), not a thread ID. Configure alerts in /forums.",
                    html_escape(&label)
                ),
            };
            reply_text(ctx, msg).await;
            return Ok(());
        }
        reply_text(
            ctx,
            format!(
                "{} <code>{thread_id}</code> {}.",
                lang.pick("Тема", "Thread"),
                lang.pick("не найдена", "not found")
            ),
        )
        .await;
        return Ok(());
    }
    reply_text(
        ctx,
        format!(
            "{}: {}",
            lang.pick("Не удалось получить тему", "Failed to fetch thread"),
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
    lang: Lang,
    offset_min: i64,
) -> Result<(), StorageError> {
    let thread_id = match parse_ref(reference, lang) {
        Ok(id) => id,
        Err(error) => {
            reply_text(
                ctx,
                format!(
                    "{}: {}.",
                    lang.pick("Не удалось распознать тему", "Invalid thread reference"),
                    html_escape(&error)
                ),
            )
            .await;
            return Ok(());
        }
    };
    let dto = match ctx.lolz.get_thread(thread_id).await {
        Ok(dto) => dto,
        Err(error) => {
            reply_thread_fetch_error(ctx, thread_id, error, lang).await?;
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
    };
    reply_view(ctx, render_thread_card(&card, lang, offset_min, now)).await;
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
    lang: Lang,
) -> Result<(), StorageError> {
    let thread_id = match parse_ref(reference, lang) {
        Ok(id) => id,
        Err(error) => {
            reply_text(
                ctx,
                format!(
                    "{}: {}.",
                    lang.pick("Не удалось распознать тему", "Invalid thread reference"),
                    html_escape(&error)
                ),
            )
            .await;
            return Ok(());
        }
    };
    let events = match parse_watch_events_or_all(events_arg) {
        Ok(events) => events,
        Err(error) => {
            reply_text(ctx, html_escape(error.message(lang))).await;
            return Ok(());
        }
    };
    let dto = match ctx.lolz.get_thread(thread_id).await {
        Ok(dto) => dto,
        Err(error) => {
            reply_thread_fetch_error(ctx, thread_id, error, lang).await?;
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
                    "{}: {}",
                    lang.pick(
                        "Не удалось получить стартовый пост темы",
                        "Failed to fetch thread baseline post"
                    ),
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
        "<h3>{}</h3><p><b>{}</b></p><p>{}: {}</p>",
        lang.pick("Подписка добавлена", "Subscription added"),
        html_escape(&truncate_chars(&info.title, 80)),
        lang.pick("События", "Events"),
        html_escape(events.label(lang))
    );
    reply_view(
        ctx,
        RenderedView::with_keyboard(
            text,
            keyboard(vec![
                vec![url_button(
                    lang.pick("Открыть тему", "Open thread"),
                    info.view_url,
                )],
                vec![
                    callback_button(
                        lang.pick("Подписка", "Subscription"),
                        Callback::SubscriptionDetail(thread_id).encode(),
                    ),
                    callback_button(lang.pick("Меню", "Menu"), Callback::Menu.encode()),
                ],
            ]),
        ),
    )
    .await;
    Ok(())
}

async fn handle_unwatch_command(
    ctx: &AppContext,
    reference: &str,
    lang: Lang,
) -> Result<(), StorageError> {
    let thread_id = match parse_ref(reference, lang) {
        Ok(id) => id,
        Err(error) => {
            reply_text(
                ctx,
                format!(
                    "{}: {}.",
                    lang.pick("Не удалось распознать тему", "Invalid thread reference"),
                    html_escape(&error)
                ),
            )
            .await;
            return Ok(());
        }
    };
    let removed = ctx.db.remove_subscription(thread_id).await?;
    let text = if removed {
        format!(
            "{}: <code>{thread_id}</code>.",
            lang.pick("Подписка удалена", "Subscription removed")
        )
    } else {
        format!(
            "{}: <code>{thread_id}</code>.",
            lang.pick("Подписки не было", "Not subscribed")
        )
    };
    reply_text(ctx, text).await;
    Ok(())
}

async fn handle_forums_command(
    ctx: &AppContext,
    action: ForumAction,
    now: i64,
    lang: Lang,
) -> Result<(), StorageError> {
    let invalid_id = lang.pick(
        "ID раздела должен быть положительным числом.",
        "Forum ID must be a positive integer.",
    );
    match action {
        ForumAction::List => {
            let forums = ctx.db.list_forums().await?;
            reply_view(ctx, render_forums(&forums, lang)).await;
        }
        ForumAction::Add(raw) => {
            let Ok(forum_id) = raw.parse::<i64>() else {
                reply_text(ctx, invalid_id).await;
                return Ok(());
            };
            if forum_id <= 0 {
                reply_text(ctx, invalid_id).await;
                return Ok(());
            }
            let forum = match ctx.lolz.get_forum(forum_id).await {
                Ok(forum) => forum,
                Err(error) => {
                    reply_text(
                        ctx,
                        format!(
                            "{}: {}",
                            lang.pick("Не удалось получить раздел", "Failed to fetch forum"),
                            html_escape(&error.to_string())
                        ),
                    )
                    .await;
                    return Ok(());
                }
            };
            let title = if forum.title.trim().is_empty() {
                format!("{} {forum_id}", lang.pick("Раздел", "Forum"))
            } else {
                forum.title.trim().to_owned()
            };
            let added = ctx.db.add_forum(forum_id, &title, now).await?;
            let text = if added {
                format!(
                    "{}: <b>{}</b> (<code>{forum_id}</code>).",
                    lang.pick("Раздел добавлен", "Forum added"),
                    html_escape(&title)
                )
            } else {
                format!(
                    "{}: <code>{forum_id}</code>.",
                    lang.pick("Раздел уже отслеживается", "Forum already tracked")
                )
            };
            reply_text(ctx, text).await;
        }
        ForumAction::Remove(raw) => {
            let Ok(forum_id) = raw.parse::<i64>() else {
                reply_text(ctx, invalid_id).await;
                return Ok(());
            };
            let removed = ctx.db.remove_forum(forum_id).await?;
            let text = if removed {
                format!(
                    "{}: <code>{forum_id}</code>.",
                    lang.pick("Раздел удалён", "Forum removed")
                )
            } else {
                format!(
                    "{}: <code>{forum_id}</code>.",
                    lang.pick("Раздел не отслеживался", "Forum was not tracked")
                )
            };
            reply_text(ctx, text).await;
        }
        ForumAction::Alert { forum_id, mode } => {
            let Ok(forum_id) = forum_id.parse::<i64>() else {
                reply_text(ctx, invalid_id).await;
                return Ok(());
            };
            let mode = match AlertMode::parse(&mode) {
                Ok(mode) => mode,
                Err(error) => {
                    reply_text(ctx, html_escape(error.message(lang))).await;
                    return Ok(());
                }
            };
            let updated = ctx.db.set_forum_alert_mode(forum_id, mode).await?;
            let text = if updated {
                format!(
                    "{} <code>{forum_id}</code>: <b>{}</b>.",
                    lang.pick("Бампы раздела", "Forum bump alerts"),
                    mode.label(lang)
                )
            } else {
                format!(
                    "{}: <code>{forum_id}</code>.",
                    lang.pick("Раздел не отслеживается", "Forum is not tracked")
                )
            };
            reply_text(ctx, text).await;
        }
        ForumAction::New { forum_id, enabled } => {
            let Ok(forum_id) = forum_id.parse::<i64>() else {
                reply_text(ctx, invalid_id).await;
                return Ok(());
            };
            let enabled = match enabled.trim().to_ascii_lowercase().as_str() {
                "on" | "1" | "true" | "вкл" => true,
                "off" | "0" | "false" | "выкл" => false,
                _ => {
                    reply_text(ctx, lang.pick("Используйте on или off.", "Use on or off.")).await;
                    return Ok(());
                }
            };
            let updated = ctx.db.set_forum_alert_new(forum_id, enabled).await?;
            let text = if updated {
                let label = if enabled {
                    lang.pick("вкл", "on")
                } else {
                    lang.pick("выкл", "off")
                };
                format!(
                    "{} <code>{forum_id}</code>: <b>{label}</b>.",
                    lang.pick("Новые темы раздела", "New-thread alerts")
                )
            } else {
                format!(
                    "{}: <code>{forum_id}</code>",
                    lang.pick("Раздел не отслеживается", "Forum is not tracked")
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
    lang: Lang,
    offset_min: i64,
) -> Result<(), StorageError> {
    match action {
        BumpAction::List => {
            let views = load_bump_views(ctx).await?;
            reply_view(ctx, render_bump_hub(&views, now, lang, offset_min)).await;
        }
        BumpAction::Add(reference) => {
            let thread_id = match parse_ref(&reference, lang) {
                Ok(id) => id,
                Err(error) => {
                    reply_text(
                        ctx,
                        format!(
                            "{}: {}.",
                            lang.pick("Не удалось распознать тему", "Invalid thread reference"),
                            html_escape(&error)
                        ),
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
                            "{}: {}",
                            lang.pick("Не удалось получить тему", "Failed to fetch thread"),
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
                lang.pick("бамп доступен сейчас", "bump available now")
                    .to_owned()
            } else if let Some(next) = info.bump_next_available {
                format!(
                    "{} {}",
                    lang.pick("следующий бамп после", "next bump after"),
                    fmt_datetime(Some(next), offset_min)
                )
            } else {
                lang.pick("состояние бампа пока неизвестно", "bump state unknown")
                    .to_owned()
            };
            let text = if added {
                format!(
                    "<h3>{}</h3><p><b>{}</b></p><p>{state}</p>",
                    lang.pick("Автобамп добавлен", "Auto-bump added"),
                    html_escape(&truncate_chars(&info.title, 80))
                )
            } else {
                format!(
                    "{}: <code>{thread_id}</code>.",
                    lang.pick("Тема уже в автобампе", "Already in auto-bump")
                )
            };
            reply_text(ctx, text).await;
        }
        BumpAction::Remove(reference) => {
            let thread_id = match parse_ref(&reference, lang) {
                Ok(id) => id,
                Err(error) => {
                    reply_text(
                        ctx,
                        format!(
                            "{}: {}.",
                            lang.pick("Не удалось распознать тему", "Invalid thread reference"),
                            html_escape(&error)
                        ),
                    )
                    .await;
                    return Ok(());
                }
            };
            let removed = ctx.db.remove_bump_thread(thread_id).await?;
            let text = if removed {
                format!(
                    "{}: <code>{thread_id}</code>.",
                    lang.pick("Тема убрана из автобампа", "Removed from auto-bump")
                )
            } else {
                format!(
                    "{}: <code>{thread_id}</code>.",
                    lang.pick("Темы не было в автобампе", "Not in auto-bump")
                )
            };
            reply_text(ctx, text).await;
        }
        BumpAction::Now(reference) => {
            let thread_id = match parse_ref(&reference, lang) {
                Ok(id) => id,
                Err(error) => {
                    reply_text(
                        ctx,
                        format!(
                            "{}: {}.",
                            lang.pick("Не удалось распознать тему", "Invalid thread reference"),
                            html_escape(&error)
                        ),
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
                            "{}: {}",
                            lang.pick("Не удалось получить тему", "Failed to fetch thread"),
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
                reply_view(ctx, render_bump_confirm(&info, lang, offset_min)).await;
            } else {
                reply_view(ctx, render_not_due(&info, lang, offset_min)).await;
            }
        }
    }
    Ok(())
}

fn render_not_due(info: &ThreadInfo, lang: Lang, offset_min: i64) -> RenderedView {
    let reason = if let Some(next) = info.bump_next_available {
        format!(
            "{} <code>{}</code>",
            lang.pick("КД до", "Cooldown until"),
            fmt_datetime(Some(next), offset_min)
        )
    } else if let Some(error) = &info.bump_error {
        html_escape(&truncate_chars(error, 160))
    } else {
        lang.pick("бамп недоступен", "bump unavailable").to_owned()
    };
    let text = format!(
        "<h3>{}</h3><p><b>{}</b></p><p>{reason}</p>",
        lang.pick("Бамп пока недоступен", "Bump not available yet"),
        html_escape(&truncate_chars(&info.title, 80))
    );
    RenderedView::with_keyboard(text, back_keyboard(lang))
}

async fn handle_top_command(
    ctx: &AppContext,
    raw_forum: Option<&str>,
    recent: bool,
    now: i64,
    lang: Lang,
    offset_min: i64,
) -> Result<(), StorageError> {
    let forums = ctx.db.list_forums().await?;
    if forums.is_empty() {
        reply_text(
            ctx,
            lang.pick(
                "Разделы не отслеживаются. Добавьте их в разделе «Разделы» в меню.",
                "No tracked forums. Add them in the Forums section of the menu.",
            ),
        )
        .await;
        return Ok(());
    }
    let forum_id = match raw_forum {
        Some(raw) => match raw.parse::<i64>() {
            Ok(id) if forums.iter().any(|forum| forum.forum_id == id) => id,
            _ => {
                reply_text(
                    ctx,
                    lang.pick("Этот раздел не отслеживается.", "Forum is not tracked."),
                )
                .await;
                return Ok(());
            }
        },
        None => forums.first().map(|forum| forum.forum_id).unwrap_or(0),
    };
    if recent {
        let rows = ctx.db.recent_bumps(forum_id, 10).await?;
        reply_view(
            ctx,
            render_recent_bumps(forum_id, &forums, &rows, lang, offset_min),
        )
        .await;
    } else {
        let rows = ctx
            .db
            .top_bumpers(forum_id, now.saturating_sub(7 * 86_400), 12)
            .await?;
        reply_view(
            ctx,
            render_top(forum_id, &forums, &rows, 7, lang, offset_min),
        )
        .await;
    }
    Ok(())
}

async fn handle_settings_command(
    ctx: &AppContext,
    action: SettingsAction,
    now: i64,
    lang: Lang,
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
                    let active_lang = settings.lang;
                    let text = format!(
                        "<p>{}: <code>{}</code> = <b>{}</b></p>{}",
                        active_lang.pick("Сохранено", "Saved"),
                        html_escape(&key),
                        html_escape(&normalized),
                        render_settings(&settings).text
                    );
                    reply_view(
                        ctx,
                        RenderedView::with_keyboard(text, back_keyboard(active_lang)),
                    )
                    .await;
                }
                Err(error) => {
                    let message = match &error {
                        crate::storage::settings::SettingUpdateError::Value(value) => {
                            value.message(lang).to_owned()
                        }
                        crate::storage::settings::SettingUpdateError::Storage(_) => lang
                            .pick(
                                "Внутренняя ошибка базы данных. Подробности в логах.",
                                "Internal database error. Check logs.",
                            )
                            .to_owned(),
                    };
                    reply_text(
                        ctx,
                        format!(
                            "{}: {}",
                            lang.pick("Не удалось сохранить", "Failed to save"),
                            html_escape(&message)
                        ),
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
    let lang = current_lang(ctx).await;
    if !is_admin_user(query.from.id, ctx.admin_id) {
        let _ = ctx
            .tg
            .answer_callback_query(&query.id, Some(lang.pick("Нет доступа", "Access denied")))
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
            if let Err(error) = ctx.db.clear_state(STATE_DIALOGUE).await {
                tracing::warn!(%error, "failed to clear dialogue state");
            }
            show_view(
                ctx,
                target,
                RenderedView::with_keyboard(
                    lang.pick("Неизвестное действие.", "Unknown action."),
                    back_keyboard(lang),
                ),
            )
            .await;
            return;
        }
    };
    if let Err(error) = dispatch_callback(ctx, callback, target, lang).await {
        tracing::warn!(%error, "callback handler failed");
        show_view(
            ctx,
            target,
            RenderedView::with_keyboard(
                lang.pick(
                    "Внутренняя ошибка базы данных. Подробности в логах.",
                    "Internal database error. Check logs.",
                ),
                back_keyboard(lang),
            ),
        )
        .await;
    }
}

async fn dispatch_callback(
    ctx: &AppContext,
    callback: Callback,
    target: Option<(i64, i32)>,
    lang: Lang,
) -> Result<(), StorageError> {
    let now = now_epoch();
    let offset_min = current_offset(ctx).await;
    if !matches!(callback, Callback::CancelDialogue(_)) {
        ctx.db.clear_state(STATE_DIALOGUE).await?;
    }
    match callback {
        Callback::Menu => {
            let data = load_menu_data(ctx).await?;
            show_view(ctx, target, render_menu(&data, now)).await;
        }
        Callback::Help => {
            show_view(ctx, target, render_help_view(lang)).await;
        }
        Callback::Top(forum_id) => {
            let forums = ctx.db.list_forums().await?;
            if forums.iter().any(|forum| forum.forum_id == forum_id) {
                let rows = ctx
                    .db
                    .top_bumpers(forum_id, now.saturating_sub(7 * 86_400), 12)
                    .await?;
                show_view(
                    ctx,
                    target,
                    render_top(forum_id, &forums, &rows, 7, lang, offset_min),
                )
                .await;
            } else {
                show_view(
                    ctx,
                    target,
                    RenderedView::with_keyboard(
                        lang.pick("Раздел не отслеживается.", "Forum is not tracked."),
                        back_keyboard(lang),
                    ),
                )
                .await;
            }
        }
        Callback::RecentBumps(forum_id) => {
            let forums = ctx.db.list_forums().await?;
            if forums.iter().any(|forum| forum.forum_id == forum_id) {
                let rows = ctx.db.recent_bumps(forum_id, 10).await?;
                show_view(
                    ctx,
                    target,
                    render_recent_bumps(forum_id, &forums, &rows, lang, offset_min),
                )
                .await;
            } else {
                show_view(
                    ctx,
                    target,
                    RenderedView::with_keyboard(
                        lang.pick("Раздел не отслеживается.", "Forum is not tracked."),
                        back_keyboard(lang),
                    ),
                )
                .await;
            }
        }
        Callback::Subscriptions => {
            let views = load_subscription_views(ctx).await?;
            show_view(ctx, target, render_subscriptions(&views, lang)).await;
        }
        Callback::SubscriptionList => {
            let views = load_subscription_views(ctx).await?;
            show_view(ctx, target, render_subscription_list(&views, lang)).await;
        }
        Callback::SubscriptionDetail(thread_id) => {
            let view = subscription_screen(ctx, thread_id, offset_min, lang).await?;
            show_view(ctx, target, view).await;
        }
        Callback::SubscriptionAddStart => {
            ctx.db
                .set_state(STATE_DIALOGUE, DIALOGUE_SUB_ADD, now)
                .await?;
            show_view(ctx, target, render_subscription_add_prompt(lang)).await;
        }
        Callback::SetSubscriptionReplies(thread_id, enabled) => {
            if let Some(subscription) = ctx.db.get_subscription(thread_id).await? {
                let mut events = subscription.events();
                events.replies = enabled;
                ctx.db.set_subscription_events(thread_id, events).await?;
            }
            let view = subscription_screen(ctx, thread_id, offset_min, lang).await?;
            show_view(ctx, target, view).await;
        }
        Callback::SetSubscriptionBumps(thread_id, enabled) => {
            if let Some(subscription) = ctx.db.get_subscription(thread_id).await? {
                let mut events = subscription.events();
                events.bumps = enabled;
                ctx.db.set_subscription_events(thread_id, events).await?;
            }
            let view = subscription_screen(ctx, thread_id, offset_min, lang).await?;
            show_view(ctx, target, view).await;
        }
        Callback::SetWatch(thread_id, watch) => {
            if !watch {
                let title = ctx
                    .db
                    .get_thread(thread_id)
                    .await?
                    .map(|record| record.title);
                show_view(
                    ctx,
                    target,
                    render_unwatch_confirm(title.as_deref(), thread_id, lang),
                )
                .await;
                return Ok(());
            }
            if ctx.db.get_subscription(thread_id).await?.is_none() {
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
                                            "{}: {}",
                                            lang.pick(
                                                "Не удалось получить стартовый пост темы",
                                                "Failed to fetch thread baseline post"
                                            ),
                                            html_escape(&error.to_string())
                                        ),
                                        back_keyboard(lang),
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
                                    "{}: {}",
                                    lang.pick("Не удалось подписаться", "Failed to subscribe"),
                                    html_escape(&error.to_string())
                                ),
                                back_keyboard(lang),
                            ),
                        )
                        .await;
                        return Ok(());
                    }
                }
            }
            let view = subscription_screen(ctx, thread_id, offset_min, lang).await?;
            show_view(ctx, target, view).await;
        }
        Callback::ConfirmRemoveSubscription(thread_id) => {
            ctx.db.remove_subscription(thread_id).await?;
            let views = load_subscription_views(ctx).await?;
            show_view(ctx, target, render_subscription_list(&views, lang)).await;
        }
        Callback::Forums => {
            let forums = ctx.db.list_forums().await?;
            show_view(ctx, target, render_forums(&forums, lang)).await;
        }
        Callback::ForumList => {
            let forums = ctx.db.list_forums().await?;
            show_view(ctx, target, render_forum_list(&forums, lang)).await;
        }
        Callback::ForumDetail(forum_id) => {
            let view = forum_screen(ctx, forum_id, lang).await?;
            show_view(ctx, target, view).await;
        }
        Callback::ForumAddStart => {
            ctx.db
                .set_state(STATE_DIALOGUE, DIALOGUE_FORUM_ADD, now)
                .await?;
            show_view(ctx, target, render_forum_add_prompt(lang)).await;
        }
        Callback::SetForumAlert(forum_id, mode) => {
            ctx.db.set_forum_alert_mode(forum_id, mode).await?;
            let view = forum_screen(ctx, forum_id, lang).await?;
            show_view(ctx, target, view).await;
        }
        Callback::SetForumNew(forum_id, enabled) => {
            ctx.db.set_forum_alert_new(forum_id, enabled).await?;
            let view = forum_screen(ctx, forum_id, lang).await?;
            show_view(ctx, target, view).await;
        }
        Callback::RemoveForum(forum_id) => {
            let forum = ctx.db.get_forum(forum_id).await?;
            show_view(
                ctx,
                target,
                render_remove_forum_confirm(forum.as_ref(), forum_id, lang),
            )
            .await;
        }
        Callback::ConfirmRemoveForum(forum_id) => {
            ctx.db.remove_forum(forum_id).await?;
            let forums = ctx.db.list_forums().await?;
            show_view(ctx, target, render_forum_list(&forums, lang)).await;
        }
        Callback::Settings => {
            let settings = ctx.db.runtime_settings().await?;
            show_view(ctx, target, render_settings(&settings)).await;
        }
        Callback::SetSettingsLang(selected) => {
            ctx.db.set_lang(selected, now).await?;
            let settings = ctx.db.runtime_settings().await?;
            show_view(ctx, target, render_settings(&settings)).await;
        }
        Callback::SetSettingsPaused(paused) => {
            ctx.db.set_paused(paused, now).await?;
            let settings = ctx.db.runtime_settings().await?;
            show_view(ctx, target, render_settings(&settings)).await;
        }
        Callback::TimezonePicker => {
            let settings = ctx.db.runtime_settings().await?;
            show_view(
                ctx,
                target,
                render_timezone_picker(settings.utc_offset_min, lang),
            )
            .await;
        }
        Callback::SetTimezone(offset_min) => {
            ctx.db
                .set_setting_validated(KEY_UTC_OFFSET, &offset_min.to_string(), now)
                .await
                .map_err(|error| match error {
                    crate::storage::settings::SettingUpdateError::Storage(storage) => storage,
                    crate::storage::settings::SettingUpdateError::Value(_) => {
                        StorageError::InvalidData("invalid timezone offset")
                    }
                })?;
            let settings = ctx.db.runtime_settings().await?;
            show_view(ctx, target, render_settings(&settings)).await;
        }
        Callback::EditQuietHours => {
            start_setting_dialogue(ctx, target, KEY_QUIET_HOURS, now, lang).await?;
        }
        Callback::EditSubInterval => {
            start_setting_dialogue(ctx, target, KEY_SUB_POLL_INTERVAL, now, lang).await?;
        }
        Callback::EditTrackInterval => {
            start_setting_dialogue(ctx, target, KEY_TRACK_INTERVAL, now, lang).await?;
        }
        Callback::EditTrackPages => {
            start_setting_dialogue(ctx, target, KEY_TRACK_PAGES, now, lang).await?;
        }
        Callback::EditBumpInterval => {
            start_setting_dialogue(ctx, target, KEY_BUMP_POLL_INTERVAL, now, lang).await?;
        }
        Callback::Status => {
            let data = load_status_data(ctx).await?;
            show_view(ctx, target, render_status(&data)).await;
        }
        Callback::SetPaused(paused) => {
            ctx.db.set_paused(paused, now).await?;
            let data = load_menu_data(ctx).await?;
            show_view(ctx, target, render_menu(&data, now)).await;
        }
        Callback::SetLang(selected) => {
            ctx.db.set_lang(selected, now).await?;
            show_view(ctx, target, render_token_memo(selected)).await;
        }
        Callback::OnboardingDone => {
            let data = load_menu_data(ctx).await?;
            show_view(ctx, target, render_menu(&data, now)).await;
        }
        Callback::TokenHelp => {
            show_view(ctx, target, render_token_help(lang)).await;
        }
        Callback::BumpList => {
            let views = load_bump_views(ctx).await?;
            show_view(ctx, target, render_bump_hub(&views, now, lang, offset_min)).await;
        }
        Callback::BumpThreads => {
            let views = load_bump_views(ctx).await?;
            show_view(ctx, target, render_bump_threads_list(&views, lang)).await;
        }
        Callback::BumpThread(thread_id) => {
            let view = bump_screen(ctx, thread_id, now, lang, offset_min).await?;
            show_view(ctx, target, view).await;
        }
        Callback::SetBumpEnabled(thread_id, enabled) => {
            ctx.db.set_bump_enabled(thread_id, enabled).await?;
            let view = bump_screen(ctx, thread_id, now, lang, offset_min).await?;
            show_view(ctx, target, view).await;
        }
        Callback::BumpAddStart => {
            ctx.db
                .set_state(STATE_DIALOGUE, DIALOGUE_BUMP_ADD, now)
                .await?;
            show_view(ctx, target, render_bump_add_prompt(lang)).await;
        }
        Callback::CancelDialogue(cancel_target) => {
            ctx.db.clear_state(STATE_DIALOGUE).await?;
            let view = match cancel_target {
                DialogueTarget::BumpAdd => {
                    let views = load_bump_views(ctx).await?;
                    render_bump_hub(&views, now, lang, offset_min)
                }
                DialogueTarget::ForumAdd => {
                    let forums = ctx.db.list_forums().await?;
                    render_forums(&forums, lang)
                }
                DialogueTarget::SubAdd => {
                    let views = load_subscription_views(ctx).await?;
                    render_subscriptions(&views, lang)
                }
                DialogueTarget::Settings => {
                    let settings = ctx.db.runtime_settings().await?;
                    render_settings(&settings)
                }
            };
            show_view(ctx, target, view).await;
        }
        Callback::BumpConfirm(thread_id) => match ctx.lolz.get_thread(thread_id).await {
            Ok(dto) => {
                let info = ThreadInfo::from(&dto);
                ctx.db.upsert_thread_meta(&info, now).await?;
                if is_bump_due(info.bump_can, info.bump_next_available, now) {
                    show_view(ctx, target, render_bump_confirm(&info, lang, offset_min)).await;
                } else {
                    show_view(ctx, target, render_not_due(&info, lang, offset_min)).await;
                }
            }
            Err(error) => {
                show_view(
                    ctx,
                    target,
                    RenderedView::with_keyboard(
                        format!(
                            "{}: {}",
                            lang.pick("Не удалось получить тему", "Failed to fetch thread"),
                            html_escape(&error.to_string())
                        ),
                        back_keyboard(lang),
                    ),
                )
                .await;
            }
        },
        Callback::BumpNow(thread_id) => match manual_bump(ctx, thread_id).await {
            Ok(ManualBumpOutcome::Bumped { payload }) => {
                show_view(ctx, target, render_event(&payload, lang, offset_min)).await;
            }
            Ok(ManualBumpOutcome::NotDue { info })
                if info.last_bump_date > 0
                    && info.last_bump_date >= now.saturating_sub(RECENT_BUMP_DEDUP_SEC) =>
            {
                tracing::debug!(thread_id, "ignored duplicate manual bump callback");
            }
            Ok(ManualBumpOutcome::NotDue { info }) => {
                show_view(ctx, target, render_not_due(&info, lang, offset_min)).await;
            }
            Err(error) => {
                show_view(
                    ctx,
                    target,
                    RenderedView::with_keyboard(
                        format!(
                            "<h3>{}</h3><p><code>{}</code></p>",
                            lang.pick("Ошибка бампа", "Bump failed"),
                            html_escape(&error.to_string())
                        ),
                        back_keyboard(lang),
                    ),
                )
                .await;
            }
        },
        Callback::RemoveBumpThread(thread_id) => {
            let title = ctx
                .db
                .get_thread(thread_id)
                .await?
                .map(|record| record.title);
            show_view(
                ctx,
                target,
                render_remove_bump_confirm(title.as_deref(), thread_id, lang),
            )
            .await;
        }
        Callback::ConfirmRemoveBumpThread(thread_id) => {
            ctx.db.remove_bump_thread(thread_id).await?;
            let views = load_bump_views(ctx).await?;
            show_view(ctx, target, render_bump_threads_list(&views, lang)).await;
        }
    }
    Ok(())
}

async fn start_setting_dialogue(
    ctx: &AppContext,
    target: Option<(i64, i32)>,
    key: &str,
    now: i64,
    lang: Lang,
) -> Result<(), StorageError> {
    let value = format!("{DIALOGUE_SETTING_PREFIX}{key}");
    ctx.db.set_state(STATE_DIALOGUE, &value, now).await?;
    let settings = ctx.db.runtime_settings().await?;
    show_view(
        ctx,
        target,
        render_setting_prompt(key, &settings, None, lang),
    )
    .await;
    Ok(())
}

async fn subscription_screen(
    ctx: &AppContext,
    thread_id: i64,
    offset_min: i64,
    lang: Lang,
) -> Result<RenderedView, StorageError> {
    match load_subscription_view(ctx, thread_id).await? {
        Some(item) => Ok(render_subscription_detail(&item, offset_min, lang)),
        None => {
            let views = load_subscription_views(ctx).await?;
            Ok(render_subscription_list(&views, lang))
        }
    }
}

async fn forum_screen(
    ctx: &AppContext,
    forum_id: i64,
    lang: Lang,
) -> Result<RenderedView, StorageError> {
    match ctx.db.get_forum(forum_id).await? {
        Some(forum) => Ok(render_forum_detail(&forum, lang)),
        None => {
            let forums = ctx.db.list_forums().await?;
            Ok(render_forum_list(&forums, lang))
        }
    }
}

async fn bump_screen(
    ctx: &AppContext,
    thread_id: i64,
    now: i64,
    lang: Lang,
    offset_min: i64,
) -> Result<RenderedView, StorageError> {
    match load_bump_view(ctx, thread_id).await? {
        Some(view) => Ok(render_bump_thread_detail(&view, now, lang, offset_min)),
        None => {
            let views = load_bump_views(ctx).await?;
            Ok(render_bump_threads_list(&views, lang))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::rate_limit_delay;

    #[test]
    fn telegram_rate_limit_delay_respects_full_retry_after() {
        assert_eq!(rate_limit_delay(Some(300), 3), 300);
        assert_eq!(rate_limit_delay(Some(0), 3), 1);
        assert_eq!(rate_limit_delay(None, 12), 12);
    }
}
