//! Pure Telegram Rich Message HTML renderers with RU/EN i18n and styled keyboards.

use frankenstein::types::InlineKeyboardMarkup;

use crate::domain::callback::Callback;
use crate::domain::event::EventPayload;
use crate::domain::i18n::Lang;
use crate::domain::settings::QuietHours;
use crate::domain::subscription::WatchEvents;
use crate::domain::text::{
    format_duration, html_attr_escape, html_escape, html_escape_limited, truncate_chars,
};
use crate::domain::thread::ThreadInfo;
use crate::storage::analytics::{RecentBump, TopBumper};
use crate::storage::bump_threads::BumpThread;
use crate::storage::forums::TrackedForum;
use crate::storage::settings::RuntimeSettings;
use crate::storage::subscriptions::Subscription;
use crate::storage::threads::ThreadRecord;
use crate::telegram::markup::{
    callback_button, danger_callback_button, keyboard, primary_callback_button,
    success_callback_button, url_button,
};

use super::time::fmt_datetime;

const COLLAPSE_CHARS: usize = 360;
const COLLAPSE_LINES: usize = 6;
const DIGEST_TEXT_CHARS: usize = 420;
const RICH_TEXT_LIMIT_UTF16: usize = 32_000;
const RICH_SAFE_BUDGET_UTF16: usize = 30_000;

/// Rendered Rich Message HTML with an optional styled inline keyboard.
#[derive(Clone, Debug)]
pub struct RenderedView {
    /// Rich Message HTML body.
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
    /// Whether auto-bump is enabled for the thread.
    pub enabled: bool,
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
            enabled: row.enabled != 0,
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
    /// Active UI language.
    pub lang: Lang,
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
    /// Cached thread URL.
    pub view_url: String,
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
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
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

fn kv_table(rows: &[(&str, String)]) -> String {
    let body = rows
        .iter()
        .map(|(k, v)| format!("<tr><td>{}</td><td>{v}</td></tr>", html_escape(k)))
        .collect::<Vec<_>>()
        .join("");
    format!("<table><tbody>{body}</tbody></table>")
}

fn render_post_block(text: &str, lang: Lang, max_escaped_utf16: usize) -> String {
    let escaped = html_escape_limited(text, max_escaped_utf16);
    if text.chars().count() > COLLAPSE_CHARS || text.lines().count() > COLLAPSE_LINES {
        let summary = lang.pick("Текст сообщения", "Message text");
        format!("<details><summary>{summary}</summary><blockquote>{escaped}</blockquote></details>")
    } else {
        format!("<blockquote>{escaped}</blockquote>")
    }
}

fn format_cooldown(view: &BumpThreadView, now: i64, lang: Lang) -> String {
    match view.next_available_at {
        Some(available_at) if available_at > now => {
            format!("<code>{}</code>", fmt_datetime(Some(available_at)))
        }
        Some(_) => format!("<b>{}</b>", lang.pick("готов сейчас", "ready now")),
        None => lang.pick("проверяется", "checking").to_owned(),
    }
}

fn format_position(pos: Option<i64>, lang: Lang) -> String {
    match pos {
        Some(pos) => format!("#{pos}"),
        None => lang.pick("не определена", "unknown").to_owned(),
    }
}

fn format_position_move(pos: Option<i64>, pos_before: Option<i64>, lang: Lang) -> String {
    match (pos, pos_before) {
        (Some(pos), Some(before)) if before != pos => format!("#{pos} ← #{before}"),
        _ => format_position(pos, lang),
    }
}

fn open_thread_btn(url: String, lang: Lang) -> frankenstein::types::InlineKeyboardButton {
    url_button(lang.pick("Открыть тему", "Open thread"), url)
}

fn menu_btn(lang: Lang) -> frankenstein::types::InlineKeyboardButton {
    callback_button(lang.pick("Меню", "Menu"), Callback::Menu.encode())
}

fn refresh_btn(data: String, lang: Lang) -> frankenstein::types::InlineKeyboardButton {
    callback_button(lang.pick("Обновить", "Refresh"), data)
}

fn lang_btn(lang: Lang) -> frankenstein::types::InlineKeyboardButton {
    callback_button(
        lang.pick("EN / Русский", "RU / English"),
        Callback::ToggleLang.encode(),
    )
}

/// Render an outbox notification payload as a Rich Message.
#[must_use]
pub fn render_event(payload: &EventPayload, lang: Lang) -> RenderedView {
    match payload {
        EventPayload::OwnBump {
            thread_id,
            title,
            view_url,
            bump_ts,
            pos,
            pos_before,
            next_available_at,
            ..
        } => {
            let mut rows = vec![
                (
                    lang.pick("Позиция", "Position"),
                    format!("<b>{}</b>", format_position_move(*pos, *pos_before, lang)),
                ),
                (
                    lang.pick("Время", "Time"),
                    format!("<code>{}</code>", fmt_datetime(Some(*bump_ts))),
                ),
            ];
            if let Some(next) = next_available_at {
                rows.push((
                    lang.pick("Следующий бамп", "Next bump"),
                    format!("<code>{}</code>", fmt_datetime(Some(*next))),
                ));
            }
            rows.push(("ID", format!("<code>{thread_id}</code>")));
            let html = format!(
                "<h3>{}</h3><p>{}</p>{}",
                lang.pick("Тема поднята", "Thread bumped"),
                title_link(title, view_url),
                kv_table(&rows),
            );
            RenderedView::with_keyboard(
                html,
                keyboard(vec![vec![
                    open_thread_btn(view_url.clone(), lang),
                    menu_btn(lang),
                ]]),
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
            my_pos,
            own,
            ..
        } => {
            let header = if *own {
                lang.pick("Бамп моей темы", "Own thread bumped").to_owned()
            } else {
                format!(
                    "{} · {forum_id}",
                    lang.pick("Бамп в разделе", "Bump in forum")
                )
            };
            let pos_text = format_position_move(Some(*pos_after), *pos_before, lang);
            let mut rows = vec![
                (
                    lang.pick("Автор", "Author"),
                    format!("<b>{}</b> (<code>{user_id}</code>)", html_escape(username)),
                ),
                (
                    lang.pick("Время", "Time"),
                    format!("<code>{}</code>", fmt_datetime(Some(*bump_ts))),
                ),
                (
                    lang.pick("Позиция", "Position"),
                    format!("<b>{pos_text}</b>"),
                ),
            ];
            if let Some(interval) = interval_sec.filter(|value| *value > 60) {
                rows.push((
                    lang.pick("Интервал", "Interval"),
                    format!("<code>{}</code>", format_duration(Some(interval), lang)),
                ));
            }
            if !*own {
                if let Some(pos) = my_pos {
                    rows.push((
                        lang.pick("Моя тема", "My thread"),
                        format!("<b>{}</b>", format_position(Some(*pos), lang)),
                    ));
                }
            }
            let html = format!(
                "<h3>{header}</h3><p>{}</p>{}",
                title_link(title, view_url),
                kv_table(&rows),
            );
            RenderedView::with_keyboard(
                html,
                keyboard(vec![vec![
                    open_thread_btn(view_url.clone(), lang),
                    menu_btn(lang),
                ]]),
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
            let rows = [
                (
                    lang.pick("Автор", "Author"),
                    format!("<b>{}</b> (<code>{user_id}</code>)", html_escape(username)),
                ),
                (
                    lang.pick("Время", "Time"),
                    format!("<code>{}</code>", fmt_datetime(Some(*bump_ts))),
                ),
                ("ID", format!("<code>{thread_id}</code>")),
            ];
            let html = format!(
                "<h3>{} · {forum_id}</h3><p>{}</p>{}",
                lang.pick("Тема поднята", "Thread bumped"),
                title_link(title, view_url),
                kv_table(&rows),
            );
            RenderedView::with_keyboard(
                html,
                keyboard(vec![vec![
                    open_thread_btn(view_url.clone(), lang),
                    menu_btn(lang),
                ]]),
            )
        }
        EventPayload::NewReplies {
            thread_id,
            title,
            view_url,
            posts,
        } => {
            let header = format!(
                "<h3>{} · {thread_id}</h3><p>{}</p>",
                lang.pick("Новые ответы", "New replies"),
                title_link(title, view_url)
            );
            let body = if posts.len() == 1 {
                if let Some(post) = posts.first() {
                    let meta = format!(
                        "<p>{}: <b>{}</b> · <code>{}</code></p>",
                        lang.pick("Автор", "Author"),
                        html_escape(&post.username),
                        fmt_datetime(Some(post.post_date))
                    );
                    if post.text.trim().is_empty() {
                        meta
                    } else {
                        let used = utf16_len(&header).saturating_add(utf16_len(&meta));
                        let budget = RICH_SAFE_BUDGET_UTF16.saturating_sub(used + 100);
                        format!("{meta}{}", render_post_block(&post.text, lang, budget))
                    }
                } else {
                    String::new()
                }
            } else {
                let count_line = format!(
                    "<p>{}: <b>{}</b></p>",
                    lang.pick("Сообщений", "Messages"),
                    posts.len()
                );
                let used = utf16_len(&header).saturating_add(utf16_len(&count_line));
                let per_post_budget = RICH_SAFE_BUDGET_UTF16
                    .saturating_sub(used)
                    .checked_div(posts.len().max(1))
                    .unwrap_or(200)
                    .saturating_sub(140)
                    .max(80);
                let items = posts
                    .iter()
                    .rev()
                    .map(|post| {
                        let text = truncate_chars(&post.text, DIGEST_TEXT_CHARS);
                        let summary = format!(
                            "{} · {}",
                            html_escape(&post.username),
                            fmt_datetime(Some(post.post_date))
                        );
                        format!(
                            "<details><summary>{summary}</summary><blockquote>{}</blockquote></details>",
                            html_escape_limited(&text, per_post_budget)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("");
                format!("{count_line}{items}")
            };
            let html = format!("{header}{body}");
            RenderedView::with_keyboard(
                html,
                keyboard(vec![vec![
                    open_thread_btn(view_url.clone(), lang),
                    menu_btn(lang),
                ]]),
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
            let header = format!(
                "<h3>{} · {}</h3><p>{}</p><p>{}: <b>{}</b> · <code>{}</code></p>",
                lang.pick("Новая тема", "New thread"),
                html_escape(forum_title),
                title_link(title, view_url),
                lang.pick("Автор", "Author"),
                html_escape(username),
                fmt_datetime(Some(*created_at))
            );
            let html = if text.trim().is_empty() {
                header
            } else {
                let budget = RICH_SAFE_BUDGET_UTF16.saturating_sub(utf16_len(&header) + 120);
                format!("{header}{}", render_post_block(text, lang, budget))
            };
            RenderedView::with_keyboard(
                html,
                keyboard(vec![vec![
                    open_thread_btn(view_url.clone(), lang),
                    menu_btn(lang),
                ]]),
            )
        }
    }
}

/// Main control panel view.
#[must_use]
pub fn render_menu(data: &MenuData, now: i64) -> RenderedView {
    let lang = data.lang;
    let state = if data.paused {
        lang.pick("пауза", "paused")
    } else {
        lang.pick("работает", "running")
    };
    let mut parts = vec![
        format!("<h3>lolz-bot · {state}</h3>"),
        format!(
            "<p>{}: <b>{}</b> · {}: <b>{}</b> · {}: <b>{}</b></p>",
            lang.pick("Разделы", "Forums"),
            data.forums,
            lang.pick("подписки", "subscriptions"),
            data.subscriptions,
            lang.pick("в очереди", "queued"),
            data.pending_events
        ),
    ];
    if data.bump_threads.is_empty() {
        parts.push(format!(
            "<p>{}</p>",
            lang.pick("Автобамп не настроен", "Auto-bump not configured")
        ));
    } else {
        let rows = data
            .bump_threads
            .iter()
            .map(|view| {
                let heading = if view.title.is_empty() {
                    format!("<b>{} {}</b>", lang.pick("Тема", "Thread"), view.thread_id)
                } else {
                    title_link(&truncate_chars(&view.title, 42), &view.view_url)
                };
                format!(
                    "<tr><td>{heading}</td><td>{}</td><td>{}</td></tr>",
                    format_position(view.pos, lang),
                    format_cooldown(view, now, lang)
                )
            })
            .collect::<Vec<_>>()
            .join("");
        parts.push(format!(
            "<table><thead><tr><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>{rows}</tbody></table>",
            lang.pick("Тема", "Thread"),
            lang.pick("Позиция", "Position"),
            lang.pick("Следующий бамп", "Next bump"),
        ));
    }
    let mut updated = Vec::new();
    if let Some(track_at) = data.last_track_at {
        updated.push(format!(
            "{} <code>{}</code>",
            lang.pick("трекер", "tracker"),
            fmt_datetime(Some(track_at))
        ));
    }
    if data.subscriptions > 0 {
        if let Some(poll_at) = data.last_poll_at {
            updated.push(format!(
                "{} <code>{}</code>",
                lang.pick("подписки", "poller"),
                fmt_datetime(Some(poll_at))
            ));
        }
    }
    if !updated.is_empty() {
        parts.push(format!(
            "<p>{}: {}</p>",
            lang.pick("Обновлено", "Updated"),
            updated.join(" · ")
        ));
    }
    if let Some(error) = data.last_error.as_deref().filter(|value| !value.is_empty()) {
        parts.push(format!(
            "<p>{}: <code>{}</code></p>",
            lang.pick("Ошибка", "Error"),
            html_escape(error)
        ));
    }

    let mut kb = vec![vec![
        callback_button(
            lang.pick("Мои темы", "My threads"),
            Callback::Positions.encode(),
        ),
        callback_button(
            lang.pick("Подписки", "Subscriptions"),
            Callback::Subscriptions.encode(),
        ),
    ]];
    if let Some(forum_id) = data.default_forum {
        kb.push(vec![
            callback_button(
                lang.pick("Топ бамперов", "Top bumpers"),
                Callback::Top(forum_id).encode(),
            ),
            callback_button(
                lang.pick("Последние бампы", "Recent bumps"),
                Callback::RecentBumps(forum_id).encode(),
            ),
        ]);
    }
    kb.push(vec![
        callback_button(lang.pick("Разделы", "Forums"), Callback::Forums.encode()),
        callback_button(
            lang.pick("Автобамп", "Auto-bump"),
            Callback::BumpList.encode(),
        ),
    ]);
    kb.push(vec![
        callback_button(
            lang.pick("Настройки", "Settings"),
            Callback::Settings.encode(),
        ),
        callback_button(lang.pick("Статус", "Status"), Callback::Status.encode()),
    ]);
    let pause_btn = if data.paused {
        success_callback_button(
            lang.pick("Возобновить", "Resume"),
            Callback::TogglePause.encode(),
        )
    } else {
        callback_button(lang.pick("Пауза", "Pause"), Callback::TogglePause.encode())
    };
    kb.push(vec![pause_btn, lang_btn(lang)]);
    RenderedView::with_keyboard(parts.join(""), keyboard(kb))
}

/// Positions and bump state view.
#[must_use]
pub fn render_positions(data: &MenuData, now: i64) -> RenderedView {
    let lang = data.lang;
    let mut html = format!("<h3>{}</h3>", lang.pick("Мои темы", "My threads"));
    if data.bump_threads.is_empty() {
        html.push_str(&format!(
            "<p>{}: <code>/bump add &lt;url|id&gt;</code></p>",
            lang.pick(
                "Темы для автобампа не добавлены",
                "No auto-bump threads configured"
            )
        ));
    } else {
        let rows = data
            .bump_threads
            .iter()
            .map(|view| {
                let heading = if view.title.is_empty() {
                    format!("<code>{}</code>", view.thread_id)
                } else {
                    title_link(&truncate_chars(&view.title, 40), &view.view_url)
                };
                format!(
                    "<tr><td>{heading}</td><td><b>{}</b></td><td><code>{}</code></td><td>{}</td></tr>",
                    format_position(view.pos, lang),
                    fmt_datetime(view.last_bump_at),
                    format_cooldown(view, now, lang)
                )
            })
            .collect::<Vec<_>>()
            .join("");
        html.push_str(&format!(
            "<table><thead><tr><th>{}</th><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>{rows}</tbody></table>",
            lang.pick("Тема", "Thread"),
            lang.pick("Позиция", "Pos"),
            lang.pick("Бамп", "Last"),
            lang.pick("Следующий", "Next"),
        ));
    }
    let kb = vec![vec![
        refresh_btn(Callback::Positions.encode(), lang),
        menu_btn(lang),
    ]];
    RenderedView::with_keyboard(html, keyboard(kb))
}

/// Top bumpers table view.
#[must_use]
pub fn render_top(
    forum_id: i64,
    forums: &[TrackedForum],
    rows: &[TopBumper],
    days: i64,
    lang: Lang,
) -> RenderedView {
    let title = forums
        .iter()
        .find(|forum| forum.forum_id == forum_id)
        .map(|forum| format!("{} ({})", forum.title, forum.forum_id))
        .unwrap_or_else(|| format!("forum {forum_id}"));
    let mut html = format!(
        "<h3>{} · {} ({days}{})</h3>",
        lang.pick("Топ бамперов", "Top bumpers"),
        html_escape(&title),
        lang.pick(" дн.", "d")
    );
    if rows.is_empty() {
        html.push_str(&format!(
            "<p>{}</p>",
            lang.pick(
                "Пока нет данных: трекер фиксирует бампы после первых циклов опроса.",
                "No data yet: bumps are recorded after the first polling cycles."
            )
        ));
    } else {
        let body = rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let interval = row.min_interval_sec.or_else(|| {
                    row.avg_interval_sec
                        .filter(|value| *value > 0.0)
                        .map(|value| value.round() as i64)
                });
                let cooldown = interval.map_or_else(
                    || "-".to_owned(),
                    |seconds| format_duration(Some(seconds), lang),
                );
                let position = row
                    .best_pos
                    .map_or_else(|| "-".to_owned(), |pos| format!("#{pos}"));
                format!(
                    "<tr><td>{}</td><td><b>{}</b></td><td>{}</td><td><code>{}</code></td><td>{position}</td><td><code>{}</code></td></tr>",
                    index.saturating_add(1),
                    html_escape(&row.username),
                    row.bump_count,
                    cooldown,
                    fmt_datetime(Some(row.last_bump_ts))
                )
            })
            .collect::<Vec<_>>()
            .join("");
        html.push_str(&format!(
            "<table><thead><tr><th>#</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>{body}</tbody></table>",
            lang.pick("Юзер", "User"),
            lang.pick("Бампы", "Bumps"),
            lang.pick("КД", "CD"),
            lang.pick("Поз.", "Pos"),
            lang.pick("Когда", "Last"),
        ));
    }
    let mut rows_kb = Vec::new();
    for chunk in forums.chunks(2) {
        rows_kb.push(
            chunk
                .iter()
                .map(|forum| {
                    let label = truncate_chars(&forum.title, 32);
                    let data = Callback::Top(forum.forum_id).encode();
                    if forum.forum_id == forum_id {
                        primary_callback_button(label, data)
                    } else {
                        callback_button(label, data)
                    }
                })
                .collect(),
        );
    }
    rows_kb.push(vec![
        refresh_btn(Callback::Top(forum_id).encode(), lang),
        menu_btn(lang),
    ]);
    RenderedView::with_keyboard(html, keyboard(rows_kb))
}

/// Recent bumps table view.
#[must_use]
pub fn render_recent_bumps(
    forum_id: i64,
    forums: &[TrackedForum],
    rows: &[RecentBump],
    lang: Lang,
) -> RenderedView {
    let title = forums
        .iter()
        .find(|forum| forum.forum_id == forum_id)
        .map(|forum| format!("{} ({})", forum.title, forum.forum_id))
        .unwrap_or_else(|| format!("forum {forum_id}"));
    let mut html = format!(
        "<h3>{} · {}</h3>",
        lang.pick("Последние бампы", "Recent bumps"),
        html_escape(&title)
    );
    if rows.is_empty() {
        html.push_str(&format!(
            "<p>{}</p>",
            lang.pick("Бампы ещё не зафиксированы.", "No bumps recorded yet.")
        ));
    } else {
        let body = rows
            .iter()
            .map(|row| {
                let pos = format_position_move(Some(row.pos_after), row.pos_before, lang);
                let interval = row
                    .interval_sec
                    .filter(|value| *value > 60)
                    .map_or_else(
                        || "-".to_owned(),
                        |value| format_duration(Some(value), lang),
                    );
                format!(
                    "<tr><td><code>{}</code></td><td><b>{}</b></td><td>{pos}</td><td><code>{interval}</code></td></tr>",
                    fmt_datetime(Some(row.bump_ts)),
                    html_escape(&row.username),
                )
            })
            .collect::<Vec<_>>()
            .join("");
        html.push_str(&format!(
            "<table><thead><tr><th>{}</th><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>{body}</tbody></table>",
            lang.pick("Время", "Time"),
            lang.pick("Юзер", "User"),
            lang.pick("Поз.", "Move"),
            lang.pick("Интервал", "Interval"),
        ));
    }
    let mut rows_kb = Vec::new();
    for chunk in forums.chunks(2) {
        rows_kb.push(
            chunk
                .iter()
                .map(|forum| {
                    let label = truncate_chars(&forum.title, 32);
                    let data = Callback::RecentBumps(forum.forum_id).encode();
                    if forum.forum_id == forum_id {
                        primary_callback_button(label, data)
                    } else {
                        callback_button(label, data)
                    }
                })
                .collect(),
        );
    }
    rows_kb.push(vec![
        refresh_btn(Callback::RecentBumps(forum_id).encode(), lang),
        menu_btn(lang),
    ]);
    RenderedView::with_keyboard(html, keyboard(rows_kb))
}

/// Subscriptions view.
#[must_use]
pub fn render_subscriptions(subs: &[SubscriptionView], lang: Lang) -> RenderedView {
    let mut html = format!(
        "<h3>{}</h3>",
        lang.pick("Подписки на темы", "Thread subscriptions")
    );
    let mut rows = Vec::new();
    if subs.is_empty() {
        html.push_str(&format!(
            "<p>{}</p><p><code>/watch &lt;url|id&gt;</code></p>",
            lang.pick("Подписок нет.", "No subscriptions yet.")
        ));
    } else {
        let mut table_rows = Vec::new();
        for item in subs {
            let heading = if item.title.is_empty() {
                format!("<code>{}</code>", item.subscription.thread_id)
            } else {
                title_link(&truncate_chars(&item.title, 44), &item.view_url)
            };
            let candidate = format!(
                "<tr><td>{heading}</td><td><code>{}</code></td><td>{}</td></tr>",
                item.subscription.thread_id,
                item.subscription.events().label(lang)
            );
            if utf16_len(&html)
                .saturating_add(utf16_len(&candidate))
                .saturating_add(200)
                > RICH_TEXT_LIMIT_UTF16
            {
                break;
            }
            table_rows.push(candidate);
            rows.push(vec![danger_callback_button(
                format!(
                    "{} {}",
                    lang.pick("Отписаться от", "Unwatch"),
                    item.subscription.thread_id
                ),
                Callback::ToggleWatch(item.subscription.thread_id).encode(),
            )]);
        }
        html.push_str(&format!(
            "<table><thead><tr><th>{}</th><th>ID</th><th>{}</th></tr></thead><tbody>{}</tbody></table>",
            lang.pick("Тема", "Thread"),
            lang.pick("События", "Events"),
            table_rows.join("")
        ));
    }
    rows.push(vec![
        refresh_btn(Callback::Subscriptions.encode(), lang),
        menu_btn(lang),
    ]);
    RenderedView::with_keyboard(html, keyboard(rows))
}

/// Tracked forums view.
#[must_use]
pub fn render_forums(forums: &[TrackedForum], lang: Lang) -> RenderedView {
    let mut html = format!("<h3>{}</h3>", lang.pick("Разделы", "Tracked forums"));
    let mut rows = Vec::new();
    if forums.is_empty() {
        html.push_str(&format!(
            "<p>{}: <code>/forums add &lt;id&gt;</code></p>",
            lang.pick("Разделы не добавлены", "No forums added")
        ));
    } else {
        let table_rows = forums
            .iter()
            .map(|forum| {
                let mode = forum
                    .mode()
                    .map(|value| value.label(lang))
                    .unwrap_or(lang.pick("ошибка", "error"));
                let new_label = if forum.watches_new() {
                    lang.pick("вкл", "on")
                } else {
                    lang.pick("выкл", "off")
                };
                let title = if forum.title.is_empty() {
                    format!("{} {}", lang.pick("Раздел", "Forum"), forum.forum_id)
                } else {
                    forum.title.clone()
                };
                let bump_btn = callback_button(
                    format!("{} {}: {mode}", lang.pick("Бампы", "Bumps"), forum.forum_id),
                    Callback::CycleForumAlert(forum.forum_id).encode(),
                );
                let new_btn = if forum.watches_new() {
                    success_callback_button(
                        format!(
                            "{} {}: {new_label}",
                            lang.pick("Новые", "New"),
                            forum.forum_id
                        ),
                        Callback::ToggleForumNew(forum.forum_id).encode(),
                    )
                } else {
                    callback_button(
                        format!(
                            "{} {}: {new_label}",
                            lang.pick("Новые", "New"),
                            forum.forum_id
                        ),
                        Callback::ToggleForumNew(forum.forum_id).encode(),
                    )
                };
                rows.push(vec![bump_btn, new_btn]);
                rows.push(vec![danger_callback_button(
                    format!(
                        "{} {}",
                        lang.pick("Убрать раздел", "Remove forum"),
                        forum.forum_id
                    ),
                    Callback::RemoveForum(forum.forum_id).encode(),
                )]);
                format!(
                    "<tr><td><b>{}</b></td><td><code>{}</code></td><td>{mode}</td><td>{new_label}</td></tr>",
                    html_escape(&title),
                    forum.forum_id
                )
            })
            .collect::<Vec<_>>()
            .join("");
        html.push_str(&format!(
            "<table><thead><tr><th>{}</th><th>ID</th><th>{}</th><th>{}</th></tr></thead><tbody>{table_rows}</tbody></table>",
            lang.pick("Раздел", "Forum"),
            lang.pick("Бампы", "Bumps"),
            lang.pick("Новые", "New"),
        ));
    }
    html.push_str(
        "<p><code>/forums add &lt;id&gt;</code> · <code>/forums new &lt;id&gt; on|off</code> · <code>/forums alert &lt;id&gt; off|above|all</code></p>",
    );
    rows.push(vec![
        refresh_btn(Callback::Forums.encode(), lang),
        menu_btn(lang),
    ]);
    RenderedView::with_keyboard(html, keyboard(rows))
}

/// Settings view.
#[must_use]
pub fn render_settings(settings: &RuntimeSettings) -> RenderedView {
    let lang = settings.lang;
    let quiet = settings
        .quiet_hours
        .map_or_else(|| "off".to_owned(), QuietHours::format);
    let rows = [
        (
            "sub_poll_interval_sec",
            format!("<b>{}</b>", settings.sub_poll_interval_sec),
            lang.pick("опрос подписок, сек", "subscription poll, sec"),
        ),
        (
            "track_interval_sec",
            format!("<b>{}</b>", settings.track_interval_sec),
            lang.pick("опрос разделов, сек", "forum tracker, sec"),
        ),
        (
            "track_pages",
            format!("<b>{}</b>", settings.track_pages),
            lang.pick("страниц на раздел", "pages per forum"),
        ),
        (
            "bump_poll_interval_sec",
            format!("<b>{}</b>", settings.bump_poll_interval_sec),
            lang.pick("перепроверка КД, сек", "cooldown re-check, sec"),
        ),
        (
            "quiet_hours",
            format!("<code>{quiet}</code>"),
            lang.pick("тихие часы, МСК", "quiet hours, MSK"),
        ),
        (
            "paused",
            format!("<b>{}</b>", if settings.paused { "1" } else { "0" }),
            lang.pick("пауза уведомлений", "notifications paused"),
        ),
        (
            "lang",
            format!("<code>{}</code>", lang.as_str()),
            lang.pick("язык интерфейса", "interface language"),
        ),
    ];
    let body = rows
        .iter()
        .map(|(k, v, d)| format!("<tr><td><code>{k}</code></td><td>{v}</td><td>{d}</td></tr>"))
        .collect::<Vec<_>>()
        .join("");
    let html = format!(
        "<h3>{}</h3><table><thead><tr><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>{body}</tbody></table><p><code>/settings set &lt;key&gt; &lt;value&gt;</code> · {}: <code>/settings set quiet_hours 23:00-09:00</code></p>",
        lang.pick("Настройки", "Settings"),
        lang.pick("Ключ", "Key"),
        lang.pick("Значение", "Value"),
        lang.pick("Описание", "Note"),
        lang.pick("пример", "example"),
    );
    let kb = vec![
        vec![
            lang_btn(lang),
            callback_button(
                lang.pick("Сменить токен", "Change token"),
                Callback::TokenHelp.encode(),
            ),
        ],
        vec![
            refresh_btn(Callback::Settings.encode(), lang),
            menu_btn(lang),
        ],
    ];
    RenderedView::with_keyboard(html, keyboard(kb))
}

/// Auto-bump section hub.
#[must_use]
pub fn render_bump_hub(threads: &[BumpThreadView], now: i64, lang: Lang) -> RenderedView {
    let total = threads.len();
    let enabled = threads.iter().filter(|view| view.enabled).count();
    let disabled = total.saturating_sub(enabled);
    let mut html = format!("<h3>{}</h3>", lang.pick("Автобамп", "Auto-bump"));
    html.push_str(&format!(
        "<p>{}: <b>{total}</b> · {}: <b>{enabled}</b> · {}: <b>{disabled}</b></p>",
        lang.pick("Тем", "Threads"),
        lang.pick("включено", "enabled"),
        lang.pick("выключено", "disabled")
    ));
    let next = threads
        .iter()
        .filter(|view| view.enabled)
        .filter_map(|view| view.next_available_at)
        .filter(|at| *at > now)
        .min();
    if let Some(next) = next {
        html.push_str(&format!(
            "<p>{}: <code>{}</code></p>",
            lang.pick("Ближайший бамп", "Next bump"),
            fmt_datetime(Some(next))
        ));
    }
    let kb = vec![
        vec![
            primary_callback_button(
                format!("{} ({total})", lang.pick("Список тем", "Thread list")),
                Callback::BumpThreads.encode(),
            ),
            callback_button(
                lang.pick("Добавить тему", "Add thread"),
                Callback::BumpAddStart.encode(),
            ),
        ],
        vec![menu_btn(lang)],
    ];
    RenderedView::with_keyboard(html, keyboard(kb))
}

/// Auto-bump thread picker.
#[must_use]
pub fn render_bump_threads_list(threads: &[BumpThreadView], lang: Lang) -> RenderedView {
    let mut html = format!(
        "<h3>{}</h3>",
        lang.pick("Список тем автобампа", "Auto-bump threads")
    );
    let mut rows = Vec::new();
    if threads.is_empty() {
        html.push_str(&format!(
            "<p>{}</p>",
            lang.pick("Тем пока нет.", "No threads yet.")
        ));
    } else {
        for view in threads {
            let mut label = if view.title.trim().is_empty() {
                format!("{} {}", lang.pick("Тема", "Thread"), view.thread_id)
            } else {
                truncate_chars(view.title.trim(), 38)
            };
            if let Some(pos) = view.pos {
                label.push_str(&format!(" · #{pos}"));
            }
            if !view.enabled {
                label.push_str(&format!(" · {}", lang.pick("выкл", "off")));
            }
            let data = Callback::BumpThread(view.thread_id).encode();
            let button = if view.enabled {
                primary_callback_button(label, data)
            } else {
                callback_button(label, data)
            };
            rows.push(vec![button]);
        }
    }
    rows.push(vec![
        callback_button(
            lang.pick("Добавить тему", "Add thread"),
            Callback::BumpAddStart.encode(),
        ),
        callback_button(lang.pick("Назад", "Back"), Callback::BumpList.encode()),
    ]);
    rows.push(vec![menu_btn(lang)]);
    RenderedView::with_keyboard(html, keyboard(rows))
}

/// One auto-bump thread card with controls.
#[must_use]
pub fn render_bump_thread_detail(view: &BumpThreadView, now: i64, lang: Lang) -> RenderedView {
    let heading = if view.title.trim().is_empty() {
        format!("{} {}", lang.pick("Тема", "Thread"), view.thread_id)
    } else {
        title_link(&truncate_chars(view.title.trim(), 80), &view.view_url)
    };
    let status = if view.enabled {
        lang.pick("включён", "enabled")
    } else {
        lang.pick("выключен", "disabled")
    };
    let mut rows = vec![
        ("ID", format!("<code>{}</code>", view.thread_id)),
        (lang.pick("Статус", "Status"), format!("<b>{status}</b>")),
        (
            lang.pick("Позиция", "Position"),
            format!("<b>{}</b>", format_position(view.pos, lang)),
        ),
        (
            lang.pick("Последний бамп", "Last bump"),
            format!("<code>{}</code>", fmt_datetime(view.last_bump_at)),
        ),
        (
            lang.pick("Следующий бамп", "Next bump"),
            format_cooldown(view, now, lang),
        ),
    ];
    if let Some(error) = view
        .last_error
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        rows.push((
            lang.pick("Ошибка", "Error"),
            format!("<code>{}</code>", html_escape(error)),
        ));
    }
    let mut kb = Vec::new();
    if !view.view_url.trim().is_empty() {
        kb.push(vec![open_thread_btn(view.view_url.clone(), lang)]);
    }
    let due = view.enabled && view.next_available_at.is_none_or(|at| at <= now);
    let mut actions = Vec::new();
    if due {
        actions.push(primary_callback_button(
            lang.pick("Бампнуть сейчас", "Bump now"),
            Callback::BumpConfirm(view.thread_id).encode(),
        ));
    }
    if view.enabled {
        actions.push(callback_button(
            lang.pick("Выключить", "Disable"),
            Callback::ToggleBumpEnabled(view.thread_id).encode(),
        ));
    } else {
        actions.push(success_callback_button(
            lang.pick("Включить", "Enable"),
            Callback::ToggleBumpEnabled(view.thread_id).encode(),
        ));
    }
    kb.push(actions);
    kb.push(vec![
        danger_callback_button(
            lang.pick("Удалить", "Delete"),
            Callback::RemoveBumpThread(view.thread_id).encode(),
        ),
        callback_button(lang.pick("Назад", "Back"), Callback::BumpThreads.encode()),
    ]);
    kb.push(vec![menu_btn(lang)]);
    let html = format!("<h3>{heading}</h3>{}", kv_table(&rows));
    RenderedView::with_keyboard(html, keyboard(kb))
}

/// Prompt asking for a thread reference to add to auto-bump.
#[must_use]
pub fn render_bump_add_prompt(lang: Lang) -> RenderedView {
    let html = format!(
        "<h3>{}</h3><p>{}</p><p>{}</p>",
        lang.pick("Добавить тему в автобамп", "Add thread to auto-bump"),
        lang.pick(
            "Отправьте ссылку или ID темы одним сообщением.",
            "Send the thread URL or ID in one message."
        ),
        lang.pick(
            "Например: <code>https://lolz.team/threads/1001/</code>",
            "Example: <code>https://lolz.team/threads/1001/</code>"
        )
    );
    let kb = vec![vec![callback_button(
        lang.pick("Отмена", "Cancel"),
        Callback::CancelDialogue.encode(),
    )]];
    RenderedView::with_keyboard(html, keyboard(kb))
}

/// Confirmation view for destructive actions.
fn render_confirm(
    question: String,
    confirm: Callback,
    cancel: Callback,
    lang: Lang,
) -> RenderedView {
    let html = format!(
        "<h3>{}</h3><p>{}</p>",
        lang.pick("Подтвердите действие", "Confirm action"),
        html_escape(&question)
    );
    let rows = vec![vec![
        danger_callback_button(
            lang.pick("Да, подтвердить", "Yes, confirm"),
            confirm.encode(),
        ),
        callback_button(lang.pick("Отмена", "Cancel"), cancel.encode()),
    ]];
    RenderedView::with_keyboard(html, keyboard(rows))
}

fn confirm_subject(
    title: Option<&str>,
    kind_ru: &str,
    kind_en: &str,
    id: i64,
    lang: Lang,
) -> String {
    match title.map(str::trim).filter(|value| !value.is_empty()) {
        Some(title) => format!("«{}» ({id})", truncate_chars(title, 42)),
        None => format!("{} {id}", lang.pick(kind_ru, kind_en)),
    }
}

/// Confirmation before removing a tracked forum.
#[must_use]
pub fn render_remove_forum_confirm(
    forum: Option<&TrackedForum>,
    forum_id: i64,
    lang: Lang,
) -> RenderedView {
    let subject = confirm_subject(
        forum.map(|value| value.title.as_str()),
        "раздел",
        "forum",
        forum_id,
        lang,
    );
    let question = match lang {
        Lang::Ru => format!("Удалить раздел {subject} из отслеживания?"),
        Lang::En => format!("Remove forum {subject} from tracking?"),
    };
    render_confirm(
        question,
        Callback::ConfirmRemoveForum(forum_id),
        Callback::Forums,
        lang,
    )
}

/// Confirmation before removing an auto-bump thread.
#[must_use]
pub fn render_remove_bump_confirm(title: Option<&str>, thread_id: i64, lang: Lang) -> RenderedView {
    let subject = confirm_subject(title, "тема", "thread", thread_id, lang);
    let question = match lang {
        Lang::Ru => format!("Убрать тему {subject} из автобампера?"),
        Lang::En => format!("Remove thread {subject} from auto-bump?"),
    };
    render_confirm(
        question,
        Callback::ConfirmRemoveBumpThread(thread_id),
        Callback::BumpThreads,
        lang,
    )
}

/// Confirmation before unwatching a subscribed thread.
#[must_use]
pub fn render_unwatch_confirm(title: Option<&str>, thread_id: i64, lang: Lang) -> RenderedView {
    let subject = confirm_subject(title, "тема", "thread", thread_id, lang);
    let question = match lang {
        Lang::Ru => format!("Отписаться от темы {subject}?"),
        Lang::En => format!("Unwatch thread {subject}?"),
    };
    render_confirm(
        question,
        Callback::ConfirmRemoveSubscription(thread_id),
        Callback::Subscriptions,
        lang,
    )
}

/// Service status view.
#[must_use]
pub fn render_status(data: &StatusData) -> RenderedView {
    let lang = data.settings.lang;
    let quiet = data
        .settings
        .quiet_hours
        .map_or_else(|| "off".to_owned(), QuietHours::format);
    let none = lang.pick("нет", "none");
    let err = |value: &Option<String>| -> String {
        value
            .as_deref()
            .filter(|text| !text.is_empty())
            .map(|text| format!("<code>{}</code>", html_escape(text)))
            .unwrap_or_else(|| none.to_owned())
    };
    let rows = [
        (
            lang.pick("Пауза", "Paused"),
            format!(
                "<b>{}</b>",
                if data.settings.paused {
                    lang.pick("да", "yes")
                } else {
                    lang.pick("нет", "no")
                }
            ),
        ),
        (
            lang.pick("Тихие часы", "Quiet hours"),
            format!("<code>{quiet}</code>"),
        ),
        (
            lang.pick("Язык", "Language"),
            format!("<code>{}</code>", lang.as_str()),
        ),
        (
            lang.pick("Разделы / подписки / автобамп", "Forums / subs / auto-bump"),
            format!(
                "<b>{}</b> / <b>{}</b> / <b>{}</b>",
                data.forums, data.subscriptions, data.bump_threads
            ),
        ),
        (
            lang.pick("Очередь outbox", "Outbox queue"),
            format!("<b>{}</b>", data.pending_events),
        ),
        ("TG offset", format!("<code>{}</code>", data.tg_offset)),
        (
            lang.pick("Трекер", "Tracker"),
            format!("<code>{}</code>", fmt_datetime(data.last_track_at)),
        ),
        (
            lang.pick("Опрос подписок", "Poller"),
            format!("<code>{}</code>", fmt_datetime(data.last_poll_at)),
        ),
        (
            lang.pick("Ошибка трекера", "Tracker error"),
            err(&data.last_track_error),
        ),
        (
            lang.pick("Ошибка подписок", "Poller error"),
            err(&data.last_poll_error),
        ),
        (
            lang.pick("Ошибка бампера", "Bumper error"),
            err(&data.last_bump_error),
        ),
    ];
    let html = format!(
        "<h3>{}</h3>{}",
        lang.pick("Статус", "Status"),
        kv_table(&rows)
    );
    let kb = vec![vec![
        refresh_btn(Callback::Status.encode(), lang),
        menu_btn(lang),
    ]];
    RenderedView::with_keyboard(html, keyboard(kb))
}

/// Thread card view.
#[must_use]
pub fn render_thread_card(card: &ThreadCard, lang: Lang) -> RenderedView {
    let info = &card.info;
    let status = if info.sticky {
        lang.pick("закреп", "pinned")
    } else if info.is_open {
        lang.pick("открыта", "open")
    } else {
        lang.pick("закрыта", "closed")
    };
    let mut rows = vec![
        ("ID", format!("<code>{}</code>", info.thread_id)),
        (
            lang.pick("Раздел", "Forum"),
            format!("<code>{}</code> · {status}", info.forum_id),
        ),
        (
            lang.pick("Автор", "Author"),
            format!(
                "<b>{}</b> (<code>{}</code>)",
                html_escape(&info.author_name),
                info.author_id
            ),
        ),
        (
            lang.pick("Ответы / просмотры", "Replies / views"),
            format!("<b>{}</b> / <b>{}</b>", info.reply_count, info.view_count),
        ),
        (
            lang.pick("Создана", "Created"),
            format!("<code>{}</code>", fmt_datetime(Some(info.post_date))),
        ),
        (
            lang.pick("Последний бамп", "Last bump"),
            format!("<code>{}</code>", fmt_datetime(Some(info.last_bump_date))),
        ),
        (
            lang.pick("Последний пост", "Last post"),
            format!("<code>{}</code>", fmt_datetime(Some(info.last_post_date))),
        ),
    ];
    if card.forum_tracked {
        rows.push((
            lang.pick("Позиция", "Position"),
            format!("<b>{}</b>", format_position(card.pos, lang)),
        ));
    }
    rows.push((
        lang.pick("Подписка", "Subscription"),
        card.watched
            .map_or(lang.pick("нет", "none"), |ev| ev.label(lang))
            .to_owned(),
    ));
    if card.auto_bump {
        let state = if info.bump_can {
            format!("<b>{}</b>", lang.pick("доступен", "ready"))
        } else {
            match info.bump_next_available {
                Some(next) => format!("<code>{}</code>", fmt_datetime(Some(next))),
                None => lang.pick("недоступен", "unavailable").to_owned(),
            }
        };
        rows.push((lang.pick("Автобамп", "Auto-bump"), state));
    }
    let html = format!(
        "<h3>{}</h3>{}",
        title_link(&info.title, &info.view_url),
        kv_table(&rows)
    );
    let mut kb = vec![vec![open_thread_btn(info.view_url.clone(), lang)]];
    let watch_btn = if card.watched.is_some() {
        danger_callback_button(
            lang.pick("Отписаться", "Unwatch"),
            Callback::ToggleWatch(info.thread_id).encode(),
        )
    } else {
        success_callback_button(
            lang.pick("Подписаться", "Watch"),
            Callback::ToggleWatch(info.thread_id).encode(),
        )
    };
    let mut actions = vec![watch_btn];
    if card.auto_bump {
        actions.push(primary_callback_button(
            lang.pick("Бампнуть сейчас", "Bump now"),
            Callback::BumpConfirm(info.thread_id).encode(),
        ));
    }
    kb.push(actions);
    kb.push(vec![menu_btn(lang)]);
    RenderedView::with_keyboard(html, keyboard(kb))
}

/// Manual bump confirmation view.
#[must_use]
pub fn render_bump_confirm(info: &ThreadInfo, lang: Lang) -> RenderedView {
    let cooldown = if info.bump_can {
        lang.pick("бамп доступен", "bump is available").to_owned()
    } else if let Some(next) = info.bump_next_available {
        format!(
            "{} <code>{}</code>",
            lang.pick("доступен после", "available after"),
            fmt_datetime(Some(next))
        )
    } else {
        info.bump_error
            .as_deref()
            .map(html_escape)
            .unwrap_or_else(|| lang.pick("бамп недоступен", "bump unavailable").to_owned())
    };
    let html = format!(
        "<h3>{}</h3><p>{}</p>{}",
        lang.pick("Подтвердить бамп?", "Confirm bump?"),
        title_link(&info.title, &info.view_url),
        kv_table(&[
            ("ID", format!("<code>{}</code>", info.thread_id)),
            (lang.pick("Состояние", "Status"), cooldown),
        ])
    );
    let rows = vec![vec![
        success_callback_button(
            lang.pick("Да, бампнуть", "Yes, bump"),
            Callback::BumpNow(info.thread_id).encode(),
        ),
        callback_button(lang.pick("Отмена", "Cancel"), Callback::Menu.encode()),
    ]];
    RenderedView::with_keyboard(html, keyboard(rows))
}

/// First-run language picker.
#[must_use]
pub fn render_onboarding() -> RenderedView {
    let html = [
        "<h3>lolz-bot</h3>",
        "<p>Выберите язык интерфейса · Choose interface language</p>",
    ]
    .join("");
    let rows = vec![vec![
        primary_callback_button("Русский", Callback::SetLang(Lang::Ru).encode()),
        primary_callback_button("English", Callback::SetLang(Lang::En).encode()),
    ]];
    RenderedView::with_keyboard(html, keyboard(rows))
}

/// Short first-run token memo shown after language selection.
#[must_use]
pub fn render_token_memo(lang: Lang) -> RenderedView {
    let body = match lang {
        Lang::Ru => [
            "<p>Токен <code>LOLZ_API_TOKEN</code> хранится только в <code>.env</code>, не в базе данных. Права: <code>read</code>, <code>post</code>.</p>",
            "<p>Выпустить или сменить токен: <a href=\"https://lolz.live/account/api\">lolz.live/account/api</a>. Инструкция также в разделе «Настройки» (<code>/settings</code>).</p>",
        ],
        Lang::En => [
            "<p><code>LOLZ_API_TOKEN</code> lives only in <code>.env</code>, never in the database. Required scopes: <code>read</code>, <code>post</code>.</p>",
            "<p>Create or rotate it at <a href=\"https://lolz.live/account/api\">lolz.live/account/api</a>. Rotation steps are also in Settings (<code>/settings</code>).</p>",
        ],
    }
    .join("");
    let html = format!("<h3>lolz-bot</h3>{body}");
    let rows = vec![vec![primary_callback_button(
        lang.pick("Я понял", "Got it"),
        Callback::OnboardingDone.encode(),
    )]];
    RenderedView::with_keyboard(html, keyboard(rows))
}

/// Instructions for rotating `LOLZ_API_TOKEN` manually via `.env`.
#[must_use]
pub fn render_token_help(lang: Lang) -> RenderedView {
    let html = match lang {
        Lang::Ru => [
            "<h3>Смена токена Lolzteam API</h3>",
            "<p>Токен не хранится в базе данных. Для замены отредактируйте <code>.env</code> (или <code>/etc/lolz-bot/lolz-bot.env</code> для Podman/systemd):</p>",
            "<table><tbody>",
            "<tr><td>1</td><td>Выпустите токен на <a href=\"https://lolz.live/account/api\">lolz.live/account/api</a> (права: <code>read</code>, <code>post</code>)</td></tr>",
            "<tr><td>2</td><td>Обновите значение <code>LOLZ_API_TOKEN=...</code> в файле <code>.env</code> (права <code>0600</code>)</td></tr>",
            "<tr><td>3</td><td>Проверьте токен: <code>lolz-bot check</code></td></tr>",
            "<tr><td>4</td><td>Перезапустите бота или <code>systemctl restart lolz-bot.service</code></td></tr>",
            "</tbody></table>",
        ]
        .join(""),
        Lang::En => [
            "<h3>Change Lolzteam API token</h3>",
            "<p>The token is not stored in SQLite. To rotate it, edit <code>.env</code> (or <code>/etc/lolz-bot/lolz-bot.env</code> for Podman/systemd):</p>",
            "<table><tbody>",
            "<tr><td>1</td><td>Create a token at <a href=\"https://lolz.live/account/api\">lolz.live/account/api</a> (scopes: <code>read</code>, <code>post</code>)</td></tr>",
            "<tr><td>2</td><td>Update <code>LOLZ_API_TOKEN=...</code> in <code>.env</code> (mode <code>0600</code>)</td></tr>",
            "<tr><td>3</td><td>Verify it: <code>lolz-bot check</code></td></tr>",
            "<tr><td>4</td><td>Restart the bot or <code>systemctl restart lolz-bot.service</code></td></tr>",
            "</tbody></table>",
        ]
        .join(""),
    };
    let rows = vec![
        vec![url_button(
            lang.pick(
                "Открыть lolz.live/account/api",
                "Open lolz.live/account/api",
            ),
            "https://lolz.live/account/api",
        )],
        vec![
            callback_button(
                lang.pick("Настройки", "Settings"),
                Callback::Settings.encode(),
            ),
            menu_btn(lang),
        ],
    ];
    RenderedView::with_keyboard(html, keyboard(rows))
}

/// Command help text.
#[must_use]
pub fn render_help(lang: Lang) -> String {
    match lang {
        Lang::Ru => [
            "<h3>Команды</h3>",
            "<table><tbody>",
            "<tr><td><code>/menu</code></td><td>панель управления и быстрые кнопки</td></tr>",
            "<tr><td><code>/forums</code></td><td>список разделов, алерты и удаление</td></tr>",
            "<tr><td><code>/forums add &lt;id&gt;</code></td><td>добавить раздел (например 910)</td></tr>",
            "<tr><td><code>/forums new &lt;id&gt; on|off</code></td><td>новые открытые темы (не старше 24ч)</td></tr>",
            "<tr><td><code>/forums alert &lt;id&gt; off|above|all</code></td><td>бампы: выкл / выше вашей темы или топ-10 / все</td></tr>",
            "<tr><td><code>/top [id]</code></td><td>топ бамперов за 7 дней с оценкой КД</td></tr>",
            "<tr><td><code>/bumps [id]</code></td><td>последние замеченные бампы</td></tr>",
            "<tr><td><code>/thread &lt;url|id&gt;</code></td><td>карточка темы с кнопками</td></tr>",
            "<tr><td><code>/watch &lt;url|id&gt; [all|replies|bumps]</code></td><td>следить за темой с текущего момента</td></tr>",
            "<tr><td><code>/unwatch &lt;url|id&gt;</code></td><td>убрать подписку на тему</td></tr>",
            "<tr><td><code>/subs</code></td><td>список подписок</td></tr>",
            "<tr><td><code>/bump</code></td><td>темы на автобампе и время КД</td></tr>",
            "<tr><td><code>/bump add|remove &lt;url|id&gt;</code></td><td>добавить или убрать автобамп</td></tr>",
            "<tr><td><code>/bump now &lt;url|id&gt;</code></td><td>ручной бамп с подтверждением</td></tr>",
            "<tr><td><code>/settings</code></td><td>интервалы, тихие часы МСК, язык</td></tr>",
            "<tr><td><code>/lang [ru|en]</code></td><td>переключить язык (ru или en)</td></tr>",
            "<tr><td><code>/status</code></td><td>время циклов, очередь, ошибки</td></tr>",
            "<tr><td><code>/pause</code> / <code>/resume</code></td><td>поставить или снять паузу уведомлений</td></tr>",
            "</tbody></table>",
        ]
        .join(""),
        Lang::En => [
            "<h3>Commands</h3>",
            "<table><tbody>",
            "<tr><td><code>/menu</code></td><td>control panel and quick toggles</td></tr>",
            "<tr><td><code>/forums</code></td><td>tracked forums, alerts, and remove buttons</td></tr>",
            "<tr><td><code>/forums add &lt;id&gt;</code></td><td>track a forum (e.g. 910)</td></tr>",
            "<tr><td><code>/forums new &lt;id&gt; on|off</code></td><td>alerts for new open threads (&lt;24h old)</td></tr>",
            "<tr><td><code>/forums alert &lt;id&gt; off|above|all</code></td><td>bumps: off / above yours or top-10 / all</td></tr>",
            "<tr><td><code>/top [id]</code></td><td>7-day top bumpers with cooldown estimate</td></tr>",
            "<tr><td><code>/bumps [id]</code></td><td>latest detected bumps</td></tr>",
            "<tr><td><code>/thread &lt;url|id&gt;</code></td><td>thread card with action buttons</td></tr>",
            "<tr><td><code>/watch &lt;url|id&gt; [all|replies|bumps]</code></td><td>watch thread from current state</td></tr>",
            "<tr><td><code>/unwatch &lt;url|id&gt;</code></td><td>stop watching a thread</td></tr>",
            "<tr><td><code>/subs</code></td><td>active subscriptions</td></tr>",
            "<tr><td><code>/bump</code></td><td>auto-bump list and next cooldowns</td></tr>",
            "<tr><td><code>/bump add|remove &lt;url|id&gt;</code></td><td>add or remove auto-bump</td></tr>",
            "<tr><td><code>/bump now &lt;url|id&gt;</code></td><td>manual bump with confirmation</td></tr>",
            "<tr><td><code>/settings</code></td><td>intervals, quiet hours (MSK), language</td></tr>",
            "<tr><td><code>/lang [ru|en]</code></td><td>switch language (ru or en)</td></tr>",
            "<tr><td><code>/status</code></td><td>last poll times, queue size, errors</td></tr>",
            "<tr><td><code>/pause</code> / <code>/resume</code></td><td>pause or resume notifications</td></tr>",
            "</tbody></table>",
        ]
        .join(""),
    }
}
