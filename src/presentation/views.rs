//! Pure Telegram view renderers. All text is HTML-escaped for parse mode HTML.

use frankenstein::types::InlineKeyboardMarkup;

use crate::domain::callback::Callback;
use crate::domain::event::EventPayload;
use crate::domain::settings::QuietHours;
use crate::domain::subscription::WatchEvents;
use crate::domain::text::{
    format_duration_ru, guess_cooldown_label, html_escape, snippet, truncate_chars,
};
use crate::domain::thread::ThreadInfo;
use crate::storage::analytics::{RecentBump, TopBumper};
use crate::storage::bump_threads::BumpThread;
use crate::storage::forums::TrackedForum;
use crate::storage::settings::RuntimeSettings;
use crate::storage::subscriptions::Subscription;
use crate::storage::threads::ThreadRecord;
use crate::telegram::markup::{callback_button, keyboard, url_button};

use super::time::{fmt_datetime_msk, fmt_hm_msk, fmt_short_msk};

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
}

/// Subscription display row.
#[derive(Clone, Debug)]
pub struct SubscriptionView {
    /// Subscription row.
    pub subscription: Subscription,
    /// Cached thread title.
    pub title: String,
}

fn format_cooldown(view: &BumpThreadView, now: i64) -> String {
    match view.next_available_at {
        Some(available_at) if available_at > now => {
            let remaining = format_duration_ru(Some(available_at - now));
            format!("до {}", fmt_datetime_msk(Some(available_at)))
                + &format!(" (через {remaining})")
        }
        Some(_) => "готов сейчас".to_owned(),
        None => "проверяется".to_owned(),
    }
}

fn format_position(pos: Option<i64>, live_pos: Option<i64>) -> String {
    match (pos, live_pos) {
        (Some(pos), Some(live)) if live > 0 && live != pos => format!("#{pos} (живая #{live})"),
        (Some(pos), _) => format!("#{pos}"),
        _ => "позиция неизвестна".to_owned(),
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
                format!("<b>{}</b>", html_escape(&truncate_chars(title, 90))),
                format!("Тема: <code>{thread_id}</code>"),
                format!("Позиция: <b>{}</b>", format_position(*pos, *live_pos)),
                format!(
                    "Время бампа: <code>{}</code>",
                    fmt_datetime_msk(Some(*bump_ts))
                ),
            ];
            if let Some(next) = next_available_at {
                lines.push(format!(
                    "Следующий бамп: <code>{}</code>",
                    fmt_datetime_msk(Some(*next))
                ));
            }
            RenderedView::with_keyboard(
                lines.join("\n"),
                keyboard(vec![vec![url_button("Открыть тему", view_url.clone())]]),
            )
        }
        EventPayload::DetectedBump {
            thread_id,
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
        } => {
            let header = if *own {
                "🖐 <b>Обнаружен бамп моей темы</b>".to_owned()
            } else {
                format!("⚡ <b>Бамп · раздел {forum_id}</b>")
            };
            let mut pos_text = if *sticky {
                format!("#{pos_after} (закреп)")
            } else if *live_pos_after > 0 && *live_pos_after != *pos_after {
                format!("#{pos_after} (живая #{live_pos_after})")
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
                format!(
                    "Автор: <b>{}</b> (<code>{user_id}</code>)",
                    html_escape(username)
                ),
                format!("Тема: {}", html_escape(&truncate_chars(title, 90))),
                format!(
                    "Позиция: {pos_text} · <code>{}</code>",
                    fmt_hm_msk(Some(*bump_ts))
                ),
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
            let _ = thread_id;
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
                format!(
                    "Автор: <b>{}</b> (<code>{user_id}</code>)",
                    html_escape(username)
                ),
                format!("Тема: {}", html_escape(&truncate_chars(title, 90))),
                format!(
                    "Тема: <code>{thread_id}</code> · <code>{}</code>",
                    fmt_hm_msk(Some(*bump_ts))
                ),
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
                format!("<b>{}</b>", html_escape(&truncate_chars(title, 90))),
            ];
            if posts.len() == 1 {
                if let Some(post) = posts.first() {
                    lines.push(format!(
                        "Автор: <b>{}</b> · <code>{}</code>",
                        html_escape(&post.username),
                        fmt_short_msk(Some(post.post_date))
                    ));
                    lines.push(String::new());
                    lines.push(format!(
                        "<blockquote>{}</blockquote>",
                        html_escape(&post.text)
                    ));
                }
            } else {
                lines.push(format!("Новых ответов: <b>{}</b>", posts.len()));
                for post in posts.iter().rev().take(5) {
                    lines.push(format!(
                        "• <b>{}</b> ({}): {}",
                        html_escape(&post.username),
                        fmt_short_msk(Some(post.post_date)),
                        html_escape(&snippet(&post.text, 120))
                    ));
                }
            }
            RenderedView::with_keyboard(
                lines.join("\n"),
                keyboard(vec![vec![url_button("Открыть тему", view_url.clone())]]),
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
            "Подписки: <b>{}</b> · разделы: <b>{}</b> · очередь: <b>{}</b>",
            data.subscriptions, data.forums, data.pending_events
        ),
    ];
    if data.bump_threads.is_empty() {
        lines
            .push("Автобамп: темы не добавлены (<code>/bump add &lt;url|id&gt;</code>)".to_owned());
    } else {
        for view in &data.bump_threads {
            lines.push(String::new());
            let title = if view.title.is_empty() {
                String::new()
            } else {
                format!(" — {}", html_escape(&truncate_chars(&view.title, 60)))
            };
            lines.push(format!("📌 <b>Тема {}</b>{title}", view.thread_id));
            lines.push(format!(
                "   {} · КД: {}",
                format_position(view.pos, view.live_pos),
                format_cooldown(view, now)
            ));
            if let Some(error) = view.last_error.as_deref().filter(|value| !value.is_empty()) {
                lines.push(format!("   ⚠ {}", html_escape(&truncate_chars(error, 80))));
            }
        }
    }
    lines.push(String::new());
    lines.push(format!(
        "Опрос подписок: {} · трекер: {}",
        fmt_short_msk(data.last_poll_at),
        fmt_short_msk(data.last_track_at)
    ));
    if let Some(error) = data.last_error.as_deref().filter(|value| !value.is_empty()) {
        lines.push(format!(
            "Ошибка: <code>{}</code>",
            html_escape(&truncate_chars(error, 120))
        ));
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
            "Темы для автобампа не добавлены: <code>/bump add &lt;url|id&gt;</code>".to_owned(),
        );
    }
    for view in &data.bump_threads {
        lines.push(String::new());
        let title = if view.title.is_empty() {
            String::new()
        } else {
            format!(" — {}", html_escape(&truncate_chars(&view.title, 70)))
        };
        lines.push(format!("<b>Тема {}</b>{title}", view.thread_id));
        lines.push(format!(
            "Позиция: <b>{}</b>",
            format_position(view.pos, view.live_pos)
        ));
        lines.push(format!(
            "Посл. бамп: <code>{}</code>",
            fmt_datetime_msk(view.last_bump_at)
        ));
        lines.push(format!("КД: {}", format_cooldown(view, now)));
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
            .unwrap_or_else(|| "—".to_owned());
        lines.push(format!(
            "{}. <b>{}</b> (<code>{}</code>) — <b>{}</b> бамп. · КД: <code>{}</code> · поз. {} · {}",
            index.saturating_add(1),
            html_escape(&row.username),
            row.user_id,
            row.bump_count,
            cooldown,
            position,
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
        lines.push("Подписок нет: <code>/watch &lt;url|id&gt;</code>".to_owned());
    }
    let mut rows = Vec::new();
    for item in subs {
        let title = if item.title.is_empty() {
            format!("тема {}", item.subscription.thread_id)
        } else {
            truncate_chars(&item.title, 70)
        };
        lines.push(format!(
            "• <code>{}</code> {} — {}",
            item.subscription.thread_id,
            html_escape(&title),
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
    let mut lines = vec!["<b>🗂 Отслеживаемые разделы</b>".to_owned()];
    if forums.is_empty() {
        lines.push("Разделы не добавлены: <code>/forums add &lt;id&gt;</code>".to_owned());
    }
    let mut rows = Vec::new();
    for forum in forums {
        let mode = forum
            .mode()
            .map(|value| value.label_ru())
            .unwrap_or("ошибка");
        let title = if forum.title.is_empty() {
            format!("Раздел {}", forum.forum_id)
        } else {
            format!("{} ({})", truncate_chars(&forum.title, 40), forum.forum_id)
        };
        lines.push(format!(
            "• <b>{}</b> — алерты: {}",
            html_escape(&title),
            mode
        ));
        rows.push(vec![
            callback_button(
                format!("Алерты: {} (сменить)", mode),
                Callback::CycleForumAlert(forum.forum_id).encode(),
            ),
            callback_button(
                format!("Удалить {}", forum.forum_id),
                Callback::RemoveForum(forum.forum_id).encode(),
            ),
        ]);
    }
    lines.push(String::new());
    lines.push("Команды: <code>/forums add &lt;id&gt;</code>, <code>/forums remove &lt;id&gt;</code>, <code>/forums alert &lt;id&gt; off|above|all</code>".to_owned());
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
         <code>sub_poll_interval_sec</code> = <b>{}</b>\n\
         <code>track_interval_sec</code> = <b>{}</b>\n\
         <code>track_pages</code> = <b>{}</b>\n\
         <code>bump_poll_interval_sec</code> = <b>{}</b>\n\
         <code>quiet_hours</code> = <b>{}</b>\n\
         <code>paused</code> = <b>{}</b>\n\n\
         Изменить: <code>/settings set &lt;key&gt; &lt;value&gt;</code>\n\
         Тихие часы (МСК): <code>/settings set quiet_hours 23:00-09:00</code> или <code>off</code>",
        settings.sub_poll_interval_sec,
        settings.track_interval_sec,
        settings.track_pages,
        settings.bump_poll_interval_sec,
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
        lines.push("Темы не добавлены: <code>/bump add &lt;url|id&gt;</code>".to_owned());
    }
    let mut rows = Vec::new();
    for view in threads {
        let title = if view.title.is_empty() {
            format!("тема {}", view.thread_id)
        } else {
            truncate_chars(&view.title, 60)
        };
        lines.push(format!(
            "• <code>{}</code> {} — {}",
            view.thread_id,
            html_escape(&title),
            format_cooldown(view, now)
        ));
        rows.push(vec![callback_button(
            format!("Убрать {}", view.thread_id),
            Callback::RemoveBumpThread(view.thread_id).encode(),
        )]);
    }
    lines.push(String::new());
    lines.push("Команды: <code>/bump add &lt;url|id&gt;</code>, <code>/bump remove &lt;url|id&gt;</code>, <code>/bump now &lt;url|id&gt;</code>".to_owned());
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
            .map(|text| html_escape(&truncate_chars(text, 120)))
            .unwrap_or_else(|| "none".to_owned())
    };
    let text = format!(
        "<b>Статус</b>\n\
         Пауза: <code>{}</code> · тихие часы: <code>{quiet}</code>\n\
         Подписки: <code>{}</code> · разделы: <code>{}</code> · автобамп: <code>{}</code>\n\
         Очередь событий: <code>{}</code> · TG offset: <code>{}</code>\n\
         Опрос подписок: <code>{}</code>\n\
         Трекер: <code>{}</code>\n\
         Ошибка подписок: <code>{}</code>\n\
         Ошибка трекера: <code>{}</code>\n\
         Ошибка бампера: <code>{}</code>",
        if data.settings.paused {
            "да"
        } else {
            "нет"
        },
        data.subscriptions,
        data.forums,
        data.bump_threads,
        data.pending_events,
        data.tg_offset,
        fmt_datetime_msk(data.last_poll_at),
        fmt_datetime_msk(data.last_track_at),
        error(&data.last_poll_error),
        error(&data.last_track_error),
        error(&data.last_bump_error),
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
        format!("<b>{}</b>", html_escape(&info.title)),
        format!(
            "Тема: <code>{}</code> · раздел <code>{}</code> · {status}",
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
            "Посл. бамп: <code>{}</code>",
            fmt_datetime_msk(Some(info.last_bump_date))
        ),
        format!(
            "Посл. пост: <code>{}</code>",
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
                    Some(next) => format!("КД до {}", fmt_datetime_msk(Some(next))),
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
        format!("КД до {}", fmt_datetime_msk(Some(next)))
    } else {
        info.bump_error
            .as_deref()
            .map(|error| html_escape(&truncate_chars(error, 120)))
            .unwrap_or_else(|| "бамп недоступен".to_owned())
    };
    let text = format!(
        "<b>Подтвердить бамп?</b>\n\n<b>{}</b>\nТема: <code>{}</code>\nСостояние: {cooldown}",
        html_escape(&truncate_chars(&info.title, 90)),
        info.thread_id
    );
    let rows = vec![vec![
        callback_button("Да, бампнуть", Callback::BumpNow(info.thread_id).encode()),
        callback_button("Отмена", Callback::Menu.encode()),
    ]];
    RenderedView::with_keyboard(text, keyboard(rows))
}

/// Command help text.
#[must_use]
pub fn render_help() -> String {
    [
        "<b>Команды</b>",
        "",
        "/menu — панель управления",
        "/thread &lt;url|id&gt; — карточка темы",
        "/watch &lt;url|id&gt; [all|replies|bumps] — подписка на тему",
        "/unwatch &lt;url|id&gt; — отписаться",
        "/subs — список подписок",
        "/forums — разделы и алерты бампов",
        "/forums add &lt;id&gt; | remove &lt;id&gt; | alert &lt;id&gt; off|above|all",
        "/bump — автобамп; /bump add|remove|now &lt;url|id&gt;",
        "/top [forum_id] — топ бамперов за 7 дней",
        "/bumps [forum_id] — последние бампы",
        "/settings — настройки; /settings set &lt;key&gt; &lt;value&gt;",
        "/status — технический статус",
        "/pause, /resume — пауза уведомлений",
    ]
    .join("\n")
}
