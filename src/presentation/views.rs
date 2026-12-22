//! Pure Telegram view renderers. All text is HTML-escaped for parse mode HTML.

use frankenstein::types::InlineKeyboardMarkup;

use crate::domain::callback::Callback;
use crate::domain::event::EventPayload;
use crate::domain::settings::QuietHours;
use crate::domain::subscription::WatchEvents;
use crate::domain::text::{
    clean_multiline, format_duration_ru, guess_cooldown_label, html_attr_escape, html_escape,
    truncate_chars,
};
use crate::domain::thread::ThreadInfo;
use crate::lolz::models::{ConversationDto, ConversationMessageDto};
use crate::storage::analytics::{RecentBump, TopBumper};
use crate::storage::bump_threads::BumpThread;
use crate::storage::forums::TrackedForum;
use crate::storage::settings::RuntimeSettings;
use crate::storage::subscriptions::Subscription;
use crate::storage::threads::ThreadRecord;
use crate::telegram::markup::{callback_button, keyboard, url_button};

use super::time::{fmt_datetime_msk, fmt_hm_msk, fmt_short_msk};

const QUOTE_EXPAND_CHARS: usize = 450;
const QUOTE_EXPAND_LINES: usize = 8;
const DIGEST_TEXT_CHARS: usize = 300;
const CONVERSATION_SHOW_MESSAGES: usize = 8;
const CONVERSATION_MESSAGE_CHARS: usize = 350;
const CONVERSATION_TITLE_CHARS: usize = 80;

/// Rendered message with an optional inline keyboard.
#[derive(Clone, Debug)]
pub struct RenderedView {
    /// HTML message text.
    pub text: String,
    /// Inline keyboard.
    pub keyboard: Option<InlineKeyboardMarkup>,
}

impl RenderedView {
    /// Text-only view.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            keyboard: None,
        }
    }

    /// View with a keyboard.
    #[must_use]
    pub fn with_keyboard(text: impl Into<String>, keyboard: InlineKeyboardMarkup) -> Self {
        Self {
            text: text.into(),
            keyboard: Some(keyboard),
        }
    }
}

/// Owned bump thread presentation data.
#[derive(Clone, Debug)]
pub struct BumpThreadView {
    /// Thread identifier.
    pub thread_id: i64,
    /// Cached title.
    pub title: String,
    /// Cached thread URL.
    pub view_url: String,
    /// Cached forum identifier.
    pub forum_id: i64,
    /// Listing position.
    pub pos: Option<i64>,
    /// Live listing position.
    pub live_pos: Option<i64>,
    /// Last bump timestamp.
    pub last_bump_at: Option<i64>,
    /// Next bump availability timestamp.
    pub next_available_at: Option<i64>,
    /// Last error.
    pub last_error: Option<String>,
}

impl BumpThreadView {
    /// Build from a bump thread row and optional cached thread record.
    #[must_use]
    pub fn from_parts(row: &BumpThread, record: Option<&ThreadRecord>) -> Self {
        Self {
            thread_id: row.thread_id,
            title: record.map(|value| value.title.clone()).unwrap_or_default(),
            view_url: record
                .map(|value| value.view_url.clone())
                .unwrap_or_default(),
            forum_id: record.map(|value| value.forum_id).unwrap_or(0),
            pos: record.and_then(|value| value.pos),
            live_pos: record.and_then(|value| value.live_pos),
            last_bump_at: row.last_bump_at,
            next_available_at: row.next_available_at,
            last_error: row.last_error.clone(),
        }
    }
}

/// Main menu data.
#[derive(Clone, Debug)]
pub struct MenuData {
    /// Whether background notifications are paused.
    pub paused: bool,
    /// Number of subscriptions.
    pub subscriptions: usize,
    /// Number of tracked forums.
    pub forums: usize,
    /// Pending outbox events.
    pub pending_events: i64,
    /// Owned bump threads.
    pub bump_threads: Vec<BumpThreadView>,
    /// Default forum for top/bumps buttons.
    pub default_forum: Option<i64>,
    /// Last subscription poll timestamp.
    pub last_poll_at: Option<i64>,
    /// Last tracker cycle timestamp.
    pub last_track_at: Option<i64>,
    /// Latest error summary, if any.
    pub last_error: Option<String>,
}

/// Service status data.
#[derive(Clone, Debug)]
pub struct StatusData {
    /// Runtime settings.
    pub settings: RuntimeSettings,
    /// Number of subscriptions.
    pub subscriptions: usize,
    /// Number of tracked forums.
    pub forums: usize,
    /// Number of auto-bump threads.
    pub bump_threads: usize,
    /// Pending outbox events.
    pub pending_events: i64,
    /// Telegram update offset.
    pub tg_offset: i64,
    /// Last subscription poll timestamp.
    pub last_poll_at: Option<i64>,
    /// Last tracker cycle timestamp.
    pub last_track_at: Option<i64>,
    /// Last subscription poll error.
    pub last_poll_error: Option<String>,
    /// Last tracker error.
    pub last_track_error: Option<String>,
    /// Last bumper error.
    pub last_bump_error: Option<String>,
    /// Last PM poll timestamp.
    pub last_pm_at: Option<i64>,
    /// Last PM poll error.
    pub last_pm_error: Option<String>,
    /// Whether private message alerts are enabled.
    pub pm_alerts: bool,
}

/// Subscription display row.
#[derive(Clone, Debug)]
pub struct SubscriptionView {
    /// Subscription row.
    pub subscription: Subscription,
    /// Cached thread title.
    pub title: String,
    /// Cached thread URL.
    pub view_url: String,
}

fn title_link(title: &str, url: &str) -> String {
    let escaped = html_escape(title);
    let trimmed_url = url.trim();
    if trimmed_url.starts_with("http://") || trimmed_url.starts_with("https://") {
        format!(
            "<a href=\"{}\"><b>{escaped}</b></a>",
            html_attr_escape(trimmed_url)
        )
    } else {
        format!("<b>{escaped}</b>")
    }
}

fn render_blockquote(text: &str) -> String {
    let escaped = html_escape(text);
    if text.chars().count() > QUOTE_EXPAND_CHARS || text.lines().count() > QUOTE_EXPAND_LINES {
        format!("<blockquote expandable>{escaped}</blockquote>")
    } else {
        format!("<blockquote>{escaped}</blockquote>")
    }
}

fn format_cooldown(view: &BumpThreadView, now: i64) -> String {
    match view.next_available_at {
        Some(available_at) if available_at > now => {
            let remaining = format_duration_ru(Some(available_at - now));
            format!(
                "<code>{}</code> (через {remaining})",
                fmt_datetime_msk(Some(available_at))
            )
        }
        Some(_) => "<b>готов сейчас</b>".to_owned(),
        None => "проверяется".to_owned(),
    }
}

fn format_position(pos: Option<i64>, live_pos: Option<i64>) -> String {
    match (pos, live_pos) {
        (Some(pos), Some(live)) if live > 0 && live != pos => {
            format!("#{pos} (без закрепов: #{live})")
        }
        (Some(pos), _) => format!("#{pos}"),
        _ => "не определена".to_owned(),
    }
}

/// Notification view for an outbox payload.
#[must_use]
pub fn render_event(payload: &EventPayload) -> RenderedView {
    match payload {
        EventPayload::OwnBump {
            thread_id,
            title,
            view_url,
            bump_ts,
            pos,
            live_pos,
            next_available_at,
            ..
        } => {
            let mut lines = vec![
                "🚀 <b>Тема поднята</b>".to_owned(),
                title_link(title, view_url),
                format!(
                    "Позиция: <b>{}</b> · <code>{}</code>",
                    format_position(*pos, *live_pos),
                    fmt_datetime_msk(Some(*bump_ts))
                ),
            ];
            if let Some(next) = next_available_at {
                lines.push(format!(
                    "Следующий бамп: <code>{}</code>",
                    fmt_datetime_msk(Some(*next))
                ));
            }
            lines.push(format!("ID: <code>{thread_id}</code>"));
            RenderedView::with_keyboard(
                lines.join("\n"),
                keyboard(vec![vec![url_button("Открыть тему", view_url.clone())]]),
            )
        }
        EventPayload::DetectedBump {
            title,
            view_url,
            forum_id,
            user_id,
            username,
            bump_ts,
            interval_sec,
            pos_before,
            pos_after,
            live_pos_after,
            sticky,
            my_pos,
            my_live_pos,
            own,
            ..
        } => {
            let header = if *own {
                "🖐 <b>Бамп моей темы</b>".to_owned()
            } else {
                format!("⚡ <b>Бамп · раздел {forum_id}</b>")
            };
            let mut pos_text = if *sticky {
                format!("#{pos_after} (закреп)")
            } else if *live_pos_after > 0 && *live_pos_after != *pos_after {
                format!("#{pos_after} (без закрепов: #{live_pos_after})")
            } else {
                format!("#{pos_after}")
            };
            if let Some(before) = pos_before {
                if before != pos_after {
                    pos_text.push_str(&format!(" ← #{before}"));
                }
            }
            let mut lines = vec![
                header,
                title_link(title, view_url),
                format!(
                    "Автор: <b>{}</b> (<code>{user_id}</code>) · <code>{}</code>",
                    html_escape(username),
                    fmt_hm_msk(Some(*bump_ts))
                ),
                format!("Позиция: <b>{pos_text}</b>"),
            ];
            if let Some(interval) = interval_sec.filter(|value| *value > 60) {
                lines.push(format!(
                    "Интервал: <code>{}</code> ({})",
                    format_duration_ru(Some(interval)),
                    guess_cooldown_label(Some(interval))
                ));
            }
            if !*own {
                if let (Some(pos), Some(live)) = (my_pos, my_live_pos) {
                    lines.push(format!(
                        "Моя тема: <b>{}</b>",
                        format_position(Some(*pos), Some(*live))
                    ));
                }
            }
            RenderedView::with_keyboard(
                lines.join("\n"),
                keyboard(vec![vec![url_button("Открыть тему", view_url.clone())]]),
            )
        }
        EventPayload::ThreadBumped {
            thread_id,
            title,
            view_url,
            forum_id,
            user_id,
            username,
            bump_ts,
        } => {
            let lines = [
                format!("⚡ <b>Тема поднята · раздел {forum_id}</b>"),
                title_link(title, view_url),
                format!(
                    "Автор: <b>{}</b> (<code>{user_id}</code>) · <code>{}</code>",
                    html_escape(username),
                    fmt_hm_msk(Some(*bump_ts))
                ),
                format!("ID: <code>{thread_id}</code>"),
            ];
            RenderedView::with_keyboard(
                lines.join("\n"),
                keyboard(vec![vec![url_button("Открыть тему", view_url.clone())]]),
            )
        }
        EventPayload::NewReplies {
            thread_id,
            title,
            view_url,
            posts,
        } => {
            let mut lines = vec![
                format!("💬 <b>Новые ответы · тема {thread_id}</b>"),
                title_link(title, view_url),
            ];
            if posts.len() == 1 {
                if let Some(post) = posts.first() {
                    lines.push(format!(
                        "Автор: <b>{}</b> · <code>{}</code>",
                        html_escape(&post.username),
                        fmt_short_msk(Some(post.post_date))
                    ));
                    if !post.text.trim().is_empty() {
                        lines.push(String::new());
                        lines.push(render_blockquote(&post.text));
                    }
                }
            } else {
                lines.push(format!("Сообщений: <b>{}</b>", posts.len()));
                lines.push(String::new());
                for post in posts.iter().rev().take(5) {
                    let text = truncate_chars(&post.text, DIGEST_TEXT_CHARS);
                    lines.push(format!(
                        "• <b>{}</b> (<code>{}</code>)\n{}",
                        html_escape(&post.username),
                        fmt_short_msk(Some(post.post_date)),
                        render_blockquote(&text)
                    ));
                }
            }
            RenderedView::with_keyboard(
                lines.join("\n"),
                keyboard(vec![vec![url_button("Открыть тему", view_url.clone())]]),
            )
        }
        EventPayload::NewThread {
            title,
            view_url,
            forum_title,
            username,
            created_at,
            text,
            ..
        } => {
            let mut lines = vec![
                format!("🆕 <b>Новая тема · {}</b>", html_escape(forum_title)),
                title_link(title, view_url),
                format!(
                    "Автор: <b>{}</b> · <code>{}</code>",
                    html_escape(username),
                    fmt_hm_msk(Some(*created_at))
                ),
            ];
            if !text.trim().is_empty() {
                lines.push(String::new());
                lines.push(render_blockquote(text));
            }
            RenderedView::with_keyboard(
                lines.join("\n"),
                keyboard(vec![vec![url_button("Открыть тему", view_url.clone())]]),
            )
        }
        EventPayload::NewPrivateMessages {
            conversation_id,
            title,
            view_url,
            is_group,
            messages,
        } => {
            let kind = if *is_group {
                "Беседа"
            } else {
                "Диалог"
            };
            let mut lines = vec![
                format!("✉️ <b>Новое сообщение · {kind} {conversation_id}</b>"),
                title_link(title, view_url),
            ];
            if messages.len() == 1 {
                if let Some(message) = messages.first() {
                    lines.push(format!(
                        "Автор: <b>{}</b> · <code>{}</code>",
                        html_escape(&message.username),
                        fmt_short_msk(Some(message.created_at))
                    ));
                    if !message.text.trim().is_empty() {
                        lines.push(String::new());
                        lines.push(render_blockquote(&message.text));
                    }
                }
            } else {
                lines.push(format!("Сообщений: <b>{}</b>", messages.len()));
                lines.push(String::new());
                for message in messages.iter().rev().take(5) {
                    let text = truncate_chars(&message.text, DIGEST_TEXT_CHARS);
                    lines.push(format!(
                        "• <b>{}</b> (<code>{}</code>)\n{}",
                        html_escape(&message.username),
                        fmt_short_msk(Some(message.created_at)),
                        render_blockquote(&text)
                    ));
                }
            }
            RenderedView::with_keyboard(
                lines.join("\n"),
                keyboard(vec![
                    vec![url_button("Открыть диалог", view_url.clone())],
                    vec![callback_button(
                        "✉️ Диалоги",
                        Callback::Conversations.encode(),
                    )],
                ]),
            )
        }
    }
}

/// Main menu view.
#[must_use]
pub fn render_menu(data: &MenuData, now: i64) -> RenderedView {
    let state = if data.paused {
        "⏸ пауза"
    } else {
        "🟢 работает"
    };
    let mut lines = vec![
        format!("<b>lolz-bot</b> · {state}"),
        format!(
            "Разделы: <b>{}</b> · подписки: <b>{}</b> · в очереди: <b>{}</b>",
            data.forums, data.subscriptions, data.pending_events
        ),
    ];
    if data.bump_threads.is_empty() {
        lines.push(String::new());
        lines.push("Автобамп не настроен: <code>/bump add &lt;ссылка или id&gt;</code>".to_owned());
    } else {
        for view in &data.bump_threads {
            lines.push(String::new());
            let heading = if view.title.is_empty() {
                format!("<b>Тема {}</b>", view.thread_id)
            } else {
                title_link(&view.title, &view.view_url)
            };
            lines.push(format!("📌 {heading}"));
            lines.push(format!(
                "Позиция: <b>{}</b>\nСледующий бамп: {}",
                format_position(view.pos, view.live_pos),
                format_cooldown(view, now)
            ));
            if let Some(error) = view.last_error.as_deref().filter(|value| !value.is_empty()) {
                lines.push(format!("⚠ <code>{}</code>", html_escape(error)));
            }
        }
    }
    let mut updated = Vec::new();
    if let Some(track_at) = data.last_track_at {
        updated.push(format!(
            "трекер <code>{}</code>",
            fmt_short_msk(Some(track_at))
        ));
    }
    if data.subscriptions > 0 {
        if let Some(poll_at) = data.last_poll_at {
            updated.push(format!(
                "подписки <code>{}</code>",
                fmt_short_msk(Some(poll_at))
            ));
        }
    }
    if !updated.is_empty() {
        lines.push(String::new());
        lines.push(format!("Обновлено: {}", updated.join(" · ")));
    }
    if let Some(error) = data.last_error.as_deref().filter(|value| !value.is_empty()) {
        lines.push(format!("⚠ Ошибка: <code>{}</code>", html_escape(error)));
    }

    let mut rows = vec![vec![
        callback_button("Мои темы", Callback::Positions.encode()),
        callback_button("Подписки", Callback::Subscriptions.encode()),
    ]];
    if let Some(forum_id) = data.default_forum {
        rows.push(vec![
            callback_button("Топ бамперов", Callback::Top(forum_id).encode()),
            callback_button("Последние бампы", Callback::RecentBumps(forum_id).encode()),
        ]);
    }
    rows.push(vec![
        callback_button("Разделы", Callback::Forums.encode()),
        callback_button("Автобамп", Callback::BumpList.encode()),
    ]);
    rows.push(vec![
        callback_button("✉️ Диалоги", Callback::Conversations.encode()),
        callback_button("Настройки", Callback::Settings.encode()),
        callback_button("Статус", Callback::Status.encode()),
    ]);
    rows.push(vec![callback_button(
        if data.paused {
            "▶ Возобновить"
        } else {
            "⏸ Пауза"
        },
        Callback::TogglePause.encode(),
    )]);
    RenderedView::with_keyboard(lines.join("\n"), keyboard(rows))
}

/// Positions and bump state view.
#[must_use]
pub fn render_positions(data: &MenuData, now: i64) -> RenderedView {
    let mut lines = vec!["<b>📊 Мои темы</b>".to_owned()];
    if data.bump_threads.is_empty() {
        lines.push(
            "Темы для автобампа не добавлены: <code>/bump add &lt;ссылка или id&gt;</code>"
                .to_owned(),
        );
    }
    for view in &data.bump_threads {
        lines.push(String::new());
        let heading = if view.title.is_empty() {
            format!("<b>Тема {}</b>", view.thread_id)
        } else {
            title_link(&view.title, &view.view_url)
        };
        lines.push(format!("📌 {heading}"));
        lines.push(format!(
            "Позиция: <b>{}</b> · ID: <code>{}</code>",
            format_position(view.pos, view.live_pos),
            view.thread_id
        ));
        lines.push(format!(
            "Последний бамп: <code>{}</code>",
            fmt_datetime_msk(view.last_bump_at)
        ));
        lines.push(format!("Следующий бамп: {}", format_cooldown(view, now)));
    }
    let rows = vec![vec![
        callback_button("🔄 Обновить", Callback::Positions.encode()),
        callback_button("🏠 Меню", Callback::Menu.encode()),
    ]];
    RenderedView::with_keyboard(lines.join("\n"), keyboard(rows))
}

/// Top bumpers view.
#[must_use]
pub fn render_top(
    forum_id: i64,
    forums: &[TrackedForum],
    rows: &[TopBumper],
    days: i64,
) -> RenderedView {
    let title = forums
        .iter()
        .find(|forum| forum.forum_id == forum_id)
        .map(|forum| format!("{} ({})", forum.title, forum.forum_id))
        .unwrap_or_else(|| format!("раздел {forum_id}"));
    let mut lines = vec![format!(
        "<b>🏆 Топ бамперов · {}</b> ({days} дн.)",
        html_escape(&title)
    )];
    if rows.is_empty() {
        lines
            .push("Пока нет данных: трекер фиксирует бампы после первых циклов опроса.".to_owned());
    }
    for (index, row) in rows.iter().enumerate() {
        let interval = row.min_interval_sec.or_else(|| {
            row.avg_interval_sec
                .filter(|value| *value > 0.0)
                .map(|value| value.round() as i64)
        });
        let cooldown = match interval {
            Some(seconds) => format!(
                "{} ({})",
                format_duration_ru(Some(seconds)),
                guess_cooldown_label(Some(seconds))
            ),
            None => "н/д".to_owned(),
        };
        let position = row
            .best_pos
            .map(|pos| format!("#{pos}"))
            .unwrap_or_else(|| "н/д".to_owned());
        lines.push(format!(
            "{}. <b>{}</b>: <b>{}</b> бамп. · КД <code>{}</code> · поз. {position} · <code>{}</code>",
            index.saturating_add(1),
            html_escape(&row.username),
            row.bump_count,
            cooldown,
            fmt_short_msk(Some(row.last_bump_ts))
        ));
    }
    let mut rows_kb = Vec::new();
    if !forums.is_empty() {
        rows_kb.push(
            forums
                .iter()
                .map(|forum| {
                    let mark = if forum.forum_id == forum_id {
                        "• "
                    } else {
                        ""
                    };
                    callback_button(
                        format!("{mark}{}", truncate_chars(&forum.title, 18)),
                        Callback::Top(forum.forum_id).encode(),
                    )
                })
                .collect(),
        );
    }
    rows_kb.push(vec![
        callback_button("🔄 Обновить", Callback::Top(forum_id).encode()),
        callback_button("🏠 Меню", Callback::Menu.encode()),
    ]);
    RenderedView::with_keyboard(lines.join("\n"), keyboard(rows_kb))
}

/// Recent bumps view.
#[must_use]
pub fn render_recent_bumps(
    forum_id: i64,
    forums: &[TrackedForum],
    rows: &[RecentBump],
) -> RenderedView {
    let title = forums
        .iter()
        .find(|forum| forum.forum_id == forum_id)
        .map(|forum| format!("{} ({})", forum.title, forum.forum_id))
        .unwrap_or_else(|| format!("раздел {forum_id}"));
    let mut lines = vec![format!(
        "<b>⏱ Последние бампы · {}</b>",
        html_escape(&title)
    )];
    if rows.is_empty() {
        lines.push("Бампы ещё не зафиксированы.".to_owned());
    }
    for row in rows {
        let mut pos = format!("#{}", row.pos_after);
        if let Some(before) = row.pos_before {
            if before != row.pos_after {
                pos.push_str(&format!("←#{before}"));
            }
        }
        let interval = row
            .interval_sec
            .filter(|value| *value > 60)
            .map(|value| {
                format!(
                    " · {} ({})",
                    format_duration_ru(Some(value)),
                    guess_cooldown_label(Some(value))
                )
            })
            .unwrap_or_default();
        lines.push(format!(
            "• <code>{}</code> <b>{}</b> → {pos}{interval}",
            fmt_short_msk(Some(row.bump_ts)),
            html_escape(&row.username)
        ));
    }
    let mut rows_kb = Vec::new();
    if !forums.is_empty() {
        rows_kb.push(
            forums
                .iter()
                .map(|forum| {
                    let mark = if forum.forum_id == forum_id {
                        "• "
                    } else {
                        ""
                    };
                    callback_button(
                        format!("{mark}{}", truncate_chars(&forum.title, 18)),
                        Callback::RecentBumps(forum.forum_id).encode(),
                    )
                })
                .collect(),
        );
    }
    rows_kb.push(vec![
        callback_button("🔄 Обновить", Callback::RecentBumps(forum_id).encode()),
        callback_button("🏠 Меню", Callback::Menu.encode()),
    ]);
    RenderedView::with_keyboard(lines.join("\n"), keyboard(rows_kb))
}

/// Subscriptions view.
#[must_use]
pub fn render_subscriptions(subs: &[SubscriptionView]) -> RenderedView {
    let mut lines = vec!["<b>🔔 Подписки на темы</b>".to_owned()];
    if subs.is_empty() {
        lines.push(
            "Подписок нет.\nДобавить тему: <code>/watch &lt;ссылка или id&gt;</code>\nСледить за новыми темами в разделе: /forums"
                .to_owned(),
        );
    }
    let mut rows = Vec::new();
    for item in subs {
        let heading = if item.title.is_empty() {
            format!("<b>Тема {}</b>", item.subscription.thread_id)
        } else {
            title_link(&item.title, &item.view_url)
        };
        lines.push(String::new());
        lines.push(format!(
            "• {heading}\nID: <code>{}</code> · события: {}",
            item.subscription.thread_id,
            item.subscription.events().label_ru()
        ));
        rows.push(vec![callback_button(
            format!("Отписаться от {}", item.subscription.thread_id),
            Callback::ToggleWatch(item.subscription.thread_id).encode(),
        )]);
    }
    rows.push(vec![
        callback_button("🔄 Обновить", Callback::Subscriptions.encode()),
        callback_button("🏠 Меню", Callback::Menu.encode()),
    ]);
    RenderedView::with_keyboard(lines.join("\n"), keyboard(rows))
}

/// Tracked forums view.
#[must_use]
pub fn render_forums(forums: &[TrackedForum]) -> RenderedView {
    let mut lines = vec!["<b>🗂 Разделы</b>".to_owned()];
    if forums.is_empty() {
        lines.push("Разделы не добавлены: <code>/forums add &lt;id&gt;</code>".to_owned());
    }
    let mut rows = Vec::new();
    for forum in forums {
        let mode = forum
            .mode()
            .map(|value| value.label_ru())
            .unwrap_or("ошибка");
        let new_label = if forum.watches_new() {
            "вкл"
        } else {
            "выкл"
        };
        let title = if forum.title.is_empty() {
            format!("Раздел {}", forum.forum_id)
        } else {
            forum.title.clone()
        };
        lines.push(String::new());
        lines.push(format!(
            "<b>{}</b> (<code>{}</code>)\nБампы: <b>{mode}</b> · новые темы: <b>{new_label}</b>",
            html_escape(&title),
            forum.forum_id
        ));
        rows.push(vec![
            callback_button(
                format!("Бампы {}: {mode}", forum.forum_id),
                Callback::CycleForumAlert(forum.forum_id).encode(),
            ),
            callback_button(
                format!("Новые {}: {new_label}", forum.forum_id),
                Callback::ToggleForumNew(forum.forum_id).encode(),
            ),
            callback_button(
                format!("Убрать {}", forum.forum_id),
                Callback::RemoveForum(forum.forum_id).encode(),
            ),
        ]);
    }
    lines.push(String::new());
    lines.push(
        "Добавить раздел: <code>/forums add &lt;id&gt;</code>\n\
         Новые темы: <code>/forums new &lt;id&gt; on|off</code>\n\
         Бампы: <code>/forums alert &lt;id&gt; off|above|all</code>"
            .to_owned(),
    );
    rows.push(vec![
        callback_button("🔄 Обновить", Callback::Forums.encode()),
        callback_button("🏠 Меню", Callback::Menu.encode()),
    ]);
    RenderedView::with_keyboard(lines.join("\n"), keyboard(rows))
}

/// Settings view.
#[must_use]
pub fn render_settings(settings: &RuntimeSettings) -> RenderedView {
    let quiet = settings
        .quiet_hours
        .map_or_else(|| "off".to_owned(), QuietHours::format);
    let text = format!(
        "<b>⚙ Настройки</b>\n\n\
         <code>sub_poll_interval_sec</code> = <b>{}</b> (опрос подписок, сек)\n\
         <code>track_interval_sec</code> = <b>{}</b> (опрос разделов, сек)\n\
         <code>track_pages</code> = <b>{}</b> (страниц на раздел)\n\
         <code>bump_poll_interval_sec</code> = <b>{}</b> (перепроверка КД, сек)\n\
         <code>pm_poll_interval_sec</code> = <b>{}</b> (опрос диалогов, сек)\n\
         <code>pm_alerts</code> = <b>{}</b> (уведомления о личных сообщениях)\n\
         <code>quiet_hours</code> = <b>{}</b> (тихие часы, МСК)\n\
         <code>paused</code> = <b>{}</b>\n\n\
         Изменить: <code>/settings set &lt;ключ&gt; &lt;значение&gt;</code>\n\
         Пример: <code>/settings set quiet_hours 23:00-09:00</code>",
        settings.sub_poll_interval_sec,
        settings.track_interval_sec,
        settings.track_pages,
        settings.bump_poll_interval_sec,
        settings.pm_poll_interval_sec,
        if settings.pm_alerts { "on" } else { "off" },
        quiet,
        if settings.paused { "1" } else { "0" },
    );
    let rows = vec![vec![
        callback_button("🔄 Обновить", Callback::Settings.encode()),
        callback_button("🏠 Меню", Callback::Menu.encode()),
    ]];
    RenderedView::with_keyboard(text, keyboard(rows))
}

/// Auto-bump threads list view.
#[must_use]
pub fn render_bump_list(threads: &[BumpThreadView], now: i64) -> RenderedView {
    let mut lines = vec!["<b>🚀 Автобамп</b>".to_owned()];
    if threads.is_empty() {
        lines.push("Темы не добавлены: <code>/bump add &lt;ссылка или id&gt;</code>".to_owned());
    }
    let mut rows = Vec::new();
    for view in threads {
        let heading = if view.title.is_empty() {
            format!("<b>Тема {}</b>", view.thread_id)
        } else {
            title_link(&view.title, &view.view_url)
        };
        lines.push(String::new());
        lines.push(format!(
            "• {heading}\nID: <code>{}</code> · следующий бамп: {}",
            view.thread_id,
            format_cooldown(view, now)
        ));
        rows.push(vec![callback_button(
            format!("Убрать {}", view.thread_id),
            Callback::RemoveBumpThread(view.thread_id).encode(),
        )]);
    }
    lines.push(String::new());
    lines.push(
        "Добавить: <code>/bump add &lt;ссылка или id&gt;</code>\n\
         Убрать: <code>/bump remove &lt;ссылка или id&gt;</code>\n\
         Поднять сейчас: <code>/bump now &lt;ссылка или id&gt;</code>"
            .to_owned(),
    );
    rows.push(vec![
        callback_button("🔄 Обновить", Callback::BumpList.encode()),
        callback_button("🏠 Меню", Callback::Menu.encode()),
    ]);
    RenderedView::with_keyboard(lines.join("\n"), keyboard(rows))
}

/// Service status view.
#[must_use]
pub fn render_status(data: &StatusData) -> RenderedView {
    let quiet = data
        .settings
        .quiet_hours
        .map_or_else(|| "off".to_owned(), QuietHours::format);
    let error = |value: &Option<String>| -> String {
        value
            .as_deref()
            .filter(|text| !text.is_empty())
            .map(html_escape)
            .unwrap_or_else(|| "нет".to_owned())
    };
    let text = format!(
        "<b>Статус</b>\n\n\
         Пауза: <b>{}</b> · тихие часы: <code>{quiet}</code>\n\
         Разделы: <b>{}</b> · подписки: <b>{}</b> · автобамп: <b>{}</b>\n\
         В очереди: <b>{}</b> · TG offset: <code>{}</code>\n\n\
         Трекер: <code>{}</code>\n\
         Опрос подписок: <code>{}</code>\n\
         Диалоги: <b>{}</b> · последний опрос: <code>{}</code>\n\n\
         Ошибки:\n\
         • трекер: <code>{}</code>\n\
         • подписки: <code>{}</code>\n\
         • бампер: <code>{}</code>\n\
         • диалоги: <code>{}</code>",
        if data.settings.paused {
            "да"
        } else {
            "нет"
        },
        data.forums,
        data.subscriptions,
        data.bump_threads,
        data.pending_events,
        data.tg_offset,
        fmt_datetime_msk(data.last_track_at),
        fmt_datetime_msk(data.last_poll_at),
        if data.pm_alerts { "вкл" } else { "выкл" },
        fmt_datetime_msk(data.last_pm_at),
        error(&data.last_track_error),
        error(&data.last_poll_error),
        error(&data.last_bump_error),
        error(&data.last_pm_error),
    );
    let rows = vec![vec![
        callback_button("🔄 Обновить", Callback::Status.encode()),
        callback_button("🏠 Меню", Callback::Menu.encode()),
    ]];
    RenderedView::with_keyboard(text, keyboard(rows))
}

/// Thread card data.
#[derive(Clone, Debug)]
pub struct ThreadCard {
    /// Live thread info.
    pub info: ThreadInfo,
    /// Watched events, when subscribed.
    pub watched: Option<WatchEvents>,
    /// Whether the containing forum is tracked.
    pub forum_tracked: bool,
    /// Whether the thread is in the auto-bump list.
    pub auto_bump: bool,
    /// Cached listing position.
    pub pos: Option<i64>,
    /// Cached live position.
    pub live_pos: Option<i64>,
}

/// Thread card view.
#[must_use]
pub fn render_thread_card(card: &ThreadCard) -> RenderedView {
    let info = &card.info;
    let status = if info.sticky {
        "закреп"
    } else if info.is_open {
        "открыта"
    } else {
        "закрыта"
    };
    let mut lines = vec![
        title_link(&info.title, &info.view_url),
        format!(
            "ID: <code>{}</code> · раздел <code>{}</code> · {status}",
            info.thread_id, info.forum_id
        ),
        format!(
            "Автор: <b>{}</b> (<code>{}</code>)",
            html_escape(&info.author_name),
            info.author_id
        ),
        format!(
            "Ответов: <b>{}</b> · просмотров: <b>{}</b>",
            info.reply_count, info.view_count
        ),
        format!(
            "Создана: <code>{}</code>",
            fmt_datetime_msk(Some(info.post_date))
        ),
        format!(
            "Последний бамп: <code>{}</code>",
            fmt_datetime_msk(Some(info.last_bump_date))
        ),
        format!(
            "Последний пост: <code>{}</code>",
            fmt_datetime_msk(Some(info.last_post_date))
        ),
    ];
    if card.forum_tracked {
        lines.push(format!(
            "Позиция в разделе: <b>{}</b>",
            format_position(card.pos, card.live_pos)
        ));
    }
    lines.push(format!(
        "Подписка: {}",
        card.watched.map_or("нет", WatchEvents::label_ru)
    ));
    if card.auto_bump {
        lines.push(format!(
            "Автобамп: да · {}",
            if info.bump_can {
                "бамп доступен".to_owned()
            } else {
                match info.bump_next_available {
                    Some(next) => format!(
                        "следующий после <code>{}</code>",
                        fmt_datetime_msk(Some(next))
                    ),
                    None => "недоступен".to_owned(),
                }
            }
        ));
    }
    let mut rows = vec![vec![url_button("Открыть тему", info.view_url.clone())]];
    let mut actions = vec![callback_button(
        if card.watched.is_some() {
            "Отписаться"
        } else {
            "Подписаться"
        },
        Callback::ToggleWatch(info.thread_id).encode(),
    )];
    if card.auto_bump {
        actions.push(callback_button(
            "Бампнуть сейчас",
            Callback::BumpConfirm(info.thread_id).encode(),
        ));
    }
    rows.push(actions);
    rows.push(vec![callback_button("🏠 Меню", Callback::Menu.encode())]);
    RenderedView::with_keyboard(lines.join("\n"), keyboard(rows))
}

/// Manual bump confirmation view.
#[must_use]
pub fn render_bump_confirm(info: &ThreadInfo) -> RenderedView {
    let cooldown = if info.bump_can {
        "бамп доступен".to_owned()
    } else if let Some(next) = info.bump_next_available {
        format!(
            "доступен после <code>{}</code>",
            fmt_datetime_msk(Some(next))
        )
    } else {
        info.bump_error
            .as_deref()
            .map(html_escape)
            .unwrap_or_else(|| "бамп недоступен".to_owned())
    };
    let text = format!(
        "<b>Подтвердить бамп?</b>\n\n{}\nID: <code>{}</code>\nСостояние: {cooldown}",
        title_link(&info.title, &info.view_url),
        info.thread_id
    );
    let rows = vec![vec![
        callback_button("Да, бампнуть", Callback::BumpNow(info.thread_id).encode()),
        callback_button("Отмена", Callback::Menu.encode()),
    ]];
    RenderedView::with_keyboard(text, keyboard(rows))
}

/// Rendered list of forum conversations.
#[must_use]
pub fn render_conversations(conversations: &[ConversationDto]) -> RenderedView {
    let mut lines = vec!["<b>✉️ Диалоги</b>".to_owned()];
    if conversations.is_empty() {
        lines.push("Диалогов нет.".to_owned());
    }
    let mut rows: Vec<Vec<frankenstein::types::InlineKeyboardButton>> = Vec::new();
    for conversation in conversations {
        let title = truncate_chars(&conversation.display_title(), CONVERSATION_TITLE_CHARS);
        let unread = if conversation.is_unread_now() {
            " · <b>непрочитано</b>"
        } else {
            ""
        };
        let kind = if conversation.is_group_chat() {
            " · беседа"
        } else {
            ""
        };
        lines.push(String::new());
        lines.push(format!(
            "• <b>{}</b> (<code>{}</code>){kind}{unread}\nСообщений: <b>{}</b> · обновлён: <code>{}</code>",
            html_escape(&title),
            conversation.conversation_id,
            conversation.conversation_message_count,
            fmt_short_msk(Some(conversation.conversation_update_date)),
        ));
        rows.push(vec![callback_button(
            format!("Открыть {}", conversation.conversation_id),
            Callback::OpenConversation(conversation.conversation_id).encode(),
        )]);
    }
    rows.push(vec![
        callback_button("🔄 Обновить", Callback::Conversations.encode()),
        callback_button("🏠 Меню", Callback::Menu.encode()),
    ]);
    RenderedView::with_keyboard(lines.join("\n"), keyboard(rows))
}

fn message_author(username: &str, user_id: i64) -> String {
    let trimmed = username.trim();
    if trimmed.is_empty() {
        format!("uid:{user_id}")
    } else {
        trimmed.to_owned()
    }
}

/// Rendered conversation with its latest messages in ascending order.
#[must_use]
pub fn render_conversation(
    conversation: &ConversationDto,
    messages: &[ConversationMessageDto],
) -> RenderedView {
    let title = truncate_chars(&conversation.display_title(), CONVERSATION_TITLE_CHARS);
    let kind = if conversation.is_group_chat() {
        "Беседа"
    } else {
        "Диалог"
    };
    let read_state = if conversation.is_unread_now() {
        "непрочитан"
    } else {
        "прочитан"
    };
    let mut lines = vec![
        format!("<b>✉️ {kind} · {}</b>", html_escape(&title)),
        format!(
            "ID: <code>{}</code> · сообщений: <b>{}</b> · {read_state}",
            conversation.conversation_id, conversation.conversation_message_count
        ),
    ];
    if messages.is_empty() {
        lines.push(String::new());
        lines.push("Сообщений пока нет.".to_owned());
    }
    let start = messages.len().saturating_sub(CONVERSATION_SHOW_MESSAGES);
    for message in messages.iter().skip(start) {
        let author = message_author(&message.creator_username, message.creator_user_id);
        let system = if message.message_is_system {
            " · системное"
        } else {
            ""
        };
        lines.push(String::new());
        lines.push(format!(
            "<b>{}</b> · <code>{}</code>{system}",
            html_escape(&author),
            fmt_short_msk(Some(message.message_create_date))
        ));
        let text = clean_multiline(message.plain_text(), CONVERSATION_MESSAGE_CHARS);
        if text.trim().is_empty() {
            lines.push("<i>без текста</i>".to_owned());
        } else {
            lines.push(render_blockquote(&text));
        }
    }
    lines.push(String::new());
    lines.push(format!(
        "Ответить: <code>/pm reply {} &lt;текст&gt;</code>",
        conversation.conversation_id
    ));
    let rows = vec![
        vec![
            callback_button(
                "🔄 Обновить",
                Callback::OpenConversation(conversation.conversation_id).encode(),
            ),
            callback_button(
                "✅ Прочитан",
                Callback::MarkConversationRead(conversation.conversation_id).encode(),
            ),
        ],
        vec![url_button("Открыть на форуме", conversation.public_url())],
        vec![
            callback_button("✉️ Диалоги", Callback::Conversations.encode()),
            callback_button("🏠 Меню", Callback::Menu.encode()),
        ],
    ];
    RenderedView::with_keyboard(lines.join("\n"), keyboard(rows))
}

/// Command help text.
#[must_use]
pub fn render_help() -> String {
    [
        "<b>Справка</b>",
        "",
        "<b>Разделы</b> (новые темы, бампы и статистика):",
        "<code>/forums</code> список и кнопки переключения",
        "<code>/forums add &lt;id&gt;</code> добавить раздел (например <code>910</code>)",
        "<code>/forums new &lt;id&gt; on|off</code> уведомлять о новых темах",
        "<code>/forums alert &lt;id&gt; off|above|all</code> алерты о бампах",
        "<code>/top [forum_id]</code> топ бамперов за 7 дней",
        "<code>/bumps [forum_id]</code> последние бампы",
        "",
        "<b>Конкретные темы</b> (ответы и бампы):",
        "<code>/thread &lt;ссылка|id&gt;</code> карточка темы",
        "<code>/watch &lt;ссылка|id&gt; [all|replies|bumps]</code> подписаться",
        "<code>/unwatch &lt;ссылка|id&gt;</code> отписаться",
        "<code>/subs</code> список подписок",
        "",
        "<b>Личные сообщения:</b>",
        "<code>/pm</code> список диалогов",
        "<code>/pm show &lt;id&gt;</code> последние сообщения",
        "<code>/pm reply &lt;id&gt; &lt;текст&gt;</code> ответить в диалог",
        "<code>/pm read &lt;id&gt;</code> отметить прочитанным",
        "<code>/pm start &lt;id|@username&gt; &lt;текст&gt;</code> начать диалог",
        "",
        "<b>Автобамп своих тем:</b>",
        "<code>/bump</code> список тем и время следующего бампа",
        "<code>/bump add|remove|now &lt;ссылка|id&gt;</code>",
        "",
        "<b>Управление:</b>",
        "<code>/menu</code> главная панель",
        "<code>/settings</code> и <code>/settings set &lt;ключ&gt; &lt;значение&gt;</code>",
        "<code>/status</code> технический статус",
        "<code>/pause</code> / <code>/resume</code> пауза уведомлений",
    ]
    .join("\n")
}
