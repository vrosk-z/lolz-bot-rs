//! Pure Telegram Rich Message HTML renderers with RU/EN i18n and styled keyboards.

use frankenstein::types::InlineKeyboardMarkup;

use crate::domain::callback::Callback;
use crate::domain::event::EventPayload;
use crate::domain::i18n::Lang;
use crate::domain::settings::{AlertMode, QuietHours};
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
    callback_button, danger_callback_button, disabled_callback_button, keyboard,
    primary_callback_button, success_callback_button, url_button,
};

use super::time::{fmt_datetime_tag, format_utc_offset};

const COLLAPSE_CHARS: usize = 360;
const COLLAPSE_LINES: usize = 6;
const DIGEST_TEXT_CHARS: usize = 420;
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
    /// Configured display UTC offset in minutes.
    pub utc_offset_min: i64,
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
    /// Last Telegram notification delivery error.
    pub last_notify_error: Option<String>,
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

fn render_post_block(text: &str, _lang: Lang, max_escaped_utf16: usize) -> String {
    let escaped = html_escape_limited(text, max_escaped_utf16);
    if text.chars().count() > COLLAPSE_CHARS || text.lines().count() > COLLAPSE_LINES {
        format!("<blockquote expandable>{escaped}</blockquote>")
    } else {
        format!("<blockquote>{escaped}</blockquote>")
    }
}

fn format_cooldown(view: &BumpThreadView, now: i64, lang: Lang, offset_min: i64) -> String {
    match view.next_available_at {
        Some(available_at) if available_at > now => {
            format!(
                "<code>{}</code>",
                fmt_datetime_tag(Some(available_at), offset_min)
            )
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

/// Render an outbox notification payload as a Rich Message.
#[must_use]
pub fn render_event(payload: &EventPayload, lang: Lang, offset_min: i64) -> RenderedView {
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
                    format!(
                        "<code>{}</code>",
                        fmt_datetime_tag(Some(*bump_ts), offset_min)
                    ),
                ),
            ];
            if let Some(next) = next_available_at {
                rows.push((
                    lang.pick("Следующий бамп", "Next bump"),
                    format!("<code>{}</code>", fmt_datetime_tag(Some(*next), offset_min)),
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
                    format!(
                        "<code>{}</code>",
                        fmt_datetime_tag(Some(*bump_ts), offset_min)
                    ),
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
                    format!(
                        "<code>{}</code>",
                        fmt_datetime_tag(Some(*bump_ts), offset_min)
                    ),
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
                        fmt_datetime_tag(Some(post.post_date), offset_min)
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
                            fmt_datetime_tag(Some(post.post_date), offset_min)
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
                fmt_datetime_tag(Some(*created_at), offset_min)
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
pub fn render_menu(data: &MenuData, _now: i64) -> RenderedView {
    let lang = data.lang;
    let state = if data.paused {
        lang.pick("пауза", "paused")
    } else {
        lang.pick("работает", "running")
    };
    let html = format!(
        "<h3>lolz-bot · {state}</h3>\
         <p>{}: <b>{}</b> · {}: <b>{}</b> · {}: <b>{}</b></p>",
        lang.pick("Разделы", "Forums"),
        data.forums,
        lang.pick("Подписки", "Subscriptions"),
        data.subscriptions,
        lang.pick("Автобамп", "Auto-bump"),
        data.bump_threads.len()
    );
    let pause_btn = if data.paused {
        success_callback_button(
            lang.pick("Возобновить", "Resume"),
            Callback::SetPaused(false).encode(),
        )
    } else {
        callback_button(
            lang.pick("Пауза", "Pause"),
            Callback::SetPaused(true).encode(),
        )
    };
    let kb = vec![
        vec![
            primary_callback_button(
                lang.pick("Автобамп", "Auto-bump"),
                Callback::BumpList.encode(),
            ),
            callback_button(
                lang.pick("Подписки", "Subscriptions"),
                Callback::Subscriptions.encode(),
            ),
        ],
        vec![
            callback_button(lang.pick("Разделы", "Forums"), Callback::Forums.encode()),
            callback_button(
                lang.pick("Настройки", "Settings"),
                Callback::Settings.encode(),
            ),
        ],
        vec![
            callback_button(lang.pick("Статус", "Status"), Callback::Status.encode()),
            callback_button(lang.pick("Команды", "Commands"), Callback::Help.encode()),
        ],
        vec![pause_btn, refresh_btn(Callback::Menu.encode(), lang)],
    ];
    RenderedView::with_keyboard(html, keyboard(kb))
}

/// Positions and bump state view.
#[must_use]
pub fn render_positions(data: &MenuData, now: i64) -> RenderedView {
    let lang = data.lang;
    let offset_min = data.utc_offset_min;
    let mut html = format!("<h3>{}</h3>", lang.pick("Мои темы", "My threads"));
    if data.bump_threads.is_empty() {
        html.push_str(&format!(
            "<p>{}</p>",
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
                    fmt_datetime_tag(view.last_bump_at, offset_min),
                    format_cooldown(view, now, lang, offset_min)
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
    offset_min: i64,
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
                    fmt_datetime_tag(Some(row.last_bump_ts), offset_min)
                )
            })
            .collect::<Vec<_>>()
            .join("");
        html.push_str(&format!(
            "<table compact striped><thead><tr><th>#</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>{body}</tbody></table>",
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
    offset_min: i64,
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
                let thread_title = if row.title.trim().is_empty() {
                    format!("<code>{}</code>", row.thread_id)
                } else {
                    title_link(
                        &truncate_chars(row.title.trim(), 36),
                        &format!("https://lolz.team/threads/{}/", row.thread_id),
                    )
                };
                format!(
                    "<tr><td><code>{}</code></td><td>{thread_title}</td><td><b>{}</b></td><td>{pos}</td><td><code>{interval}</code></td></tr>",
                    fmt_datetime_tag(Some(row.bump_ts), offset_min),
                    html_escape(&row.username),
                )
            })
            .collect::<Vec<_>>()
            .join("");
        html.push_str(&format!(
            "<table compact striped><thead><tr><th>{}</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>{body}</tbody></table>",
            lang.pick("Время", "Time"),
            lang.pick("Тема", "Thread"),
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

/// Subscriptions hub view.
#[must_use]
pub fn render_subscriptions(subs: &[SubscriptionView], lang: Lang) -> RenderedView {
    let html = format!(
        "<h3>{}</h3><p>{}: <b>{}</b></p>",
        lang.pick("Подписки на темы", "Thread subscriptions"),
        lang.pick("Активных", "Active"),
        subs.len()
    );
    let kb = vec![
        vec![
            primary_callback_button(
                format!(
                    "{} ({})",
                    lang.pick("Список подписок", "Subscriptions"),
                    subs.len()
                ),
                Callback::SubscriptionList.encode(),
            ),
            callback_button(
                lang.pick("Добавить подписку", "Add subscription"),
                Callback::SubscriptionAddStart.encode(),
            ),
        ],
        vec![menu_btn(lang)],
    ];
    RenderedView::with_keyboard(html, keyboard(kb))
}

/// Subscription picker.
#[must_use]
pub fn render_subscription_list(subs: &[SubscriptionView], lang: Lang) -> RenderedView {
    let mut html = format!("<h3>{}</h3>", lang.pick("Список подписок", "Subscriptions"));
    let mut rows = Vec::new();
    if subs.is_empty() {
        html.push_str(&format!(
            "<p>{}</p>",
            lang.pick("Подписок пока нет.", "No subscriptions yet.")
        ));
    } else {
        for item in subs {
            let mut label = if item.title.trim().is_empty() {
                format!(
                    "{} {}",
                    lang.pick("Тема", "Thread"),
                    item.subscription.thread_id
                )
            } else {
                truncate_chars(item.title.trim(), 34)
            };
            label.push_str(&format!(" · {}", item.subscription.events().label(lang)));
            rows.push(vec![callback_button(
                label,
                Callback::SubscriptionDetail(item.subscription.thread_id).encode(),
            )]);
        }
    }
    rows.push(vec![
        callback_button(
            lang.pick("Добавить подписку", "Add subscription"),
            Callback::SubscriptionAddStart.encode(),
        ),
        callback_button(lang.pick("Назад", "Back"), Callback::Subscriptions.encode()),
    ]);
    rows.push(vec![menu_btn(lang)]);
    RenderedView::with_keyboard(html, keyboard(rows))
}

/// One subscription card.
#[must_use]
pub fn render_subscription_detail(
    item: &SubscriptionView,
    offset_min: i64,
    lang: Lang,
) -> RenderedView {
    let sub = &item.subscription;
    let title = if item.title.trim().is_empty() {
        format!("{} {}", lang.pick("Тема", "Thread"), sub.thread_id)
    } else {
        title_link(&truncate_chars(item.title.trim(), 80), &item.view_url)
    };
    let events = sub.events();
    let rows = vec![
        ("ID", format!("<code>{}</code>", sub.thread_id)),
        (
            lang.pick("События", "Events"),
            format!("<b>{}</b>", events.label(lang)),
        ),
        (
            lang.pick("Подписка с", "Watching since"),
            format!(
                "<code>{}</code>",
                fmt_datetime_tag(Some(sub.created_at), offset_min)
            ),
        ),
        (
            lang.pick("Последний опрос", "Last poll"),
            format!(
                "<code>{}</code>",
                fmt_datetime_tag(sub.last_polled_at, offset_min)
            ),
        ),
    ];
    let mut kb = Vec::new();
    if !item.view_url.trim().is_empty() {
        kb.push(vec![open_thread_btn(item.view_url.clone(), lang)]);
    }
    let replies_label = if events.replies {
        lang.pick("Ответы: вкл", "Replies: on")
    } else {
        lang.pick("Ответы: выкл", "Replies: off")
    };
    let bumps_label = if events.bumps {
        lang.pick("Бампы: вкл", "Bumps: on")
    } else {
        lang.pick("Бампы: выкл", "Bumps: off")
    };
    kb.push(vec![
        callback_button(
            replies_label,
            Callback::SetSubscriptionReplies(sub.thread_id, !events.replies).encode(),
        ),
        callback_button(
            bumps_label,
            Callback::SetSubscriptionBumps(sub.thread_id, !events.bumps).encode(),
        ),
    ]);
    kb.push(vec![
        danger_callback_button(
            lang.pick("Отписаться", "Unwatch"),
            Callback::ToggleWatch(sub.thread_id).encode(),
        ),
        callback_button(
            lang.pick("Назад", "Back"),
            Callback::SubscriptionList.encode(),
        ),
    ]);
    kb.push(vec![menu_btn(lang)]);
    RenderedView::with_keyboard(format!("<h3>{title}</h3>{}", kv_table(&rows)), keyboard(kb))
}

/// Prompt asking for a thread reference to watch.
#[must_use]
pub fn render_subscription_add_prompt(lang: Lang) -> RenderedView {
    let html = format!(
        "<h3>{}</h3><p>{}</p><p>{}</p>",
        lang.pick("Добавить подписку", "Add subscription"),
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

/// Forums hub view.
#[must_use]
pub fn render_forums(forums: &[TrackedForum], lang: Lang) -> RenderedView {
    let html = format!(
        "<h3>{}</h3><p>{}: <b>{}</b></p>",
        lang.pick("Разделы", "Tracked forums"),
        lang.pick("Отслеживается", "Tracked"),
        forums.len()
    );
    let kb = vec![
        vec![
            primary_callback_button(
                format!(
                    "{} ({})",
                    lang.pick("Список разделов", "Forums"),
                    forums.len()
                ),
                Callback::ForumList.encode(),
            ),
            callback_button(
                lang.pick("Добавить раздел", "Add forum"),
                Callback::ForumAddStart.encode(),
            ),
        ],
        vec![menu_btn(lang)],
    ];
    RenderedView::with_keyboard(html, keyboard(kb))
}

/// Tracked forum picker.
#[must_use]
pub fn render_forum_list(forums: &[TrackedForum], lang: Lang) -> RenderedView {
    let mut html = format!("<h3>{}</h3>", lang.pick("Список разделов", "Forums"));
    let mut rows = Vec::new();
    if forums.is_empty() {
        html.push_str(&format!(
            "<p>{}</p>",
            lang.pick("Разделов пока нет.", "No forums yet.")
        ));
    } else {
        for forum in forums {
            let mut label = if forum.title.trim().is_empty() {
                format!("{} {}", lang.pick("Раздел", "Forum"), forum.forum_id)
            } else {
                truncate_chars(forum.title.trim(), 34)
            };
            let mode = forum
                .mode()
                .map(|value| value.label(lang))
                .unwrap_or(lang.pick("ошибка", "error"));
            label.push_str(&format!(" · {mode}"));
            if forum.watches_new() {
                label.push_str(&format!(" · {}", lang.pick("новые вкл", "new on")));
            }
            rows.push(vec![callback_button(
                label,
                Callback::ForumDetail(forum.forum_id).encode(),
            )]);
        }
    }
    rows.push(vec![
        callback_button(
            lang.pick("Добавить раздел", "Add forum"),
            Callback::ForumAddStart.encode(),
        ),
        callback_button(lang.pick("Назад", "Back"), Callback::Forums.encode()),
    ]);
    rows.push(vec![menu_btn(lang)]);
    RenderedView::with_keyboard(html, keyboard(rows))
}

/// One tracked forum card.
#[must_use]
pub fn render_forum_detail(forum: &TrackedForum, lang: Lang) -> RenderedView {
    let title = if forum.title.trim().is_empty() {
        format!("{} {}", lang.pick("Раздел", "Forum"), forum.forum_id)
    } else {
        forum.title.trim().to_owned()
    };
    let mode = forum
        .mode()
        .map(|value| value.label(lang))
        .unwrap_or(lang.pick("ошибка", "error"));
    let new_state = if forum.watches_new() {
        lang.pick("включены", "enabled")
    } else {
        lang.pick("выключены", "disabled")
    };
    let rows = vec![
        ("ID", format!("<code>{}</code>", forum.forum_id)),
        (
            lang.pick("Бампы конкурентов", "Competitor bumps"),
            format!("<b>{mode}</b>"),
        ),
        (
            lang.pick("Новые темы", "New threads"),
            format!("<b>{new_state}</b>"),
        ),
    ];
    let new_label = if forum.watches_new() {
        lang.pick("Новые темы: вкл", "New threads: on")
    } else {
        lang.pick("Новые темы: выкл", "New threads: off")
    };
    let alert_button = |mode: AlertMode, label: &str| {
        let data = Callback::SetForumAlert(forum.forum_id, mode).encode();
        if forum.mode().ok() == Some(mode) {
            primary_callback_button(label, data)
        } else {
            callback_button(label, data)
        }
    };
    let kb = vec![
        vec![
            alert_button(AlertMode::Off, lang.pick("Бампы: выкл", "Bumps: off")),
            alert_button(
                AlertMode::Above,
                lang.pick("Бампы: выше меня", "Bumps: above me"),
            ),
            alert_button(AlertMode::All, lang.pick("Бампы: все", "Bumps: all")),
        ],
        vec![callback_button(
            new_label,
            Callback::SetForumNew(forum.forum_id, !forum.watches_new()).encode(),
        )],
        vec![
            danger_callback_button(
                lang.pick("Удалить раздел", "Remove forum"),
                Callback::RemoveForum(forum.forum_id).encode(),
            ),
            callback_button(lang.pick("Назад", "Back"), Callback::ForumList.encode()),
        ],
        vec![menu_btn(lang)],
    ];
    RenderedView::with_keyboard(
        format!("<h3>{}</h3>{}", html_escape(&title), kv_table(&rows)),
        keyboard(kb),
    )
}

/// Prompt asking for a forum ID to track.
#[must_use]
pub fn render_forum_add_prompt(lang: Lang) -> RenderedView {
    let html = format!(
        "<h3>{}</h3><p>{}</p><p>{}</p>",
        lang.pick("Добавить раздел", "Add forum"),
        lang.pick(
            "Отправьте ID раздела одним сообщением.",
            "Send the forum ID in one message."
        ),
        lang.pick("Например: <code>1039</code>", "Example: <code>1039</code>")
    );
    let kb = vec![vec![callback_button(
        lang.pick("Отмена", "Cancel"),
        Callback::CancelDialogue.encode(),
    )]];
    RenderedView::with_keyboard(html, keyboard(kb))
}

/// Settings view.
#[must_use]
pub fn render_settings(settings: &RuntimeSettings) -> RenderedView {
    let lang = settings.lang;
    let quiet = settings
        .quiet_hours
        .map_or_else(|| "off".to_owned(), QuietHours::format);
    let lang_name = match lang {
        Lang::Ru => "Русский",
        Lang::En => "English",
    };
    let state = if settings.paused {
        lang.pick("пауза", "paused")
    } else {
        lang.pick("включены", "enabled")
    };
    let sec = lang.pick("с", "s");
    let rows = vec![
        (lang.pick("Язык", "Language"), lang_name.to_owned()),
        (
            lang.pick("Часовой пояс", "Timezone"),
            format_utc_offset(settings.utc_offset_min),
        ),
        (lang.pick("Уведомления", "Notifications"), state.to_owned()),
        (lang.pick("Тихие часы", "Quiet hours"), quiet),
        (
            lang.pick("Опрос подписок", "Subscription poll"),
            format!("<code>{}{sec}</code>", settings.sub_poll_interval_sec),
        ),
        (
            lang.pick("Опрос разделов", "Forum poll"),
            format!("<code>{}{sec}</code>", settings.track_interval_sec),
        ),
        (
            lang.pick("Страниц раздела", "Forum pages"),
            format!("<code>{}</code>", settings.track_pages),
        ),
        (
            lang.pick("Проверка бампера", "Bumper check"),
            format!("<code>{}{sec}</code>", settings.bump_poll_interval_sec),
        ),
    ];
    let html = format!(
        "<h3>{}</h3>{}",
        lang.pick("Настройки", "Settings"),
        kv_table(&rows)
    );
    let pause_btn = if settings.paused {
        success_callback_button(
            lang.pick("Возобновить уведомления", "Resume notifications"),
            Callback::SetSettingsPaused(false).encode(),
        )
    } else {
        callback_button(
            lang.pick("Пауза уведомлений", "Pause notifications"),
            Callback::SetSettingsPaused(true).encode(),
        )
    };
    let ru_button = if lang == Lang::Ru {
        primary_callback_button("Русский", Callback::SetSettingsLang(Lang::Ru).encode())
    } else {
        callback_button("Русский", Callback::SetSettingsLang(Lang::Ru).encode())
    };
    let en_button = if lang == Lang::En {
        primary_callback_button("English", Callback::SetSettingsLang(Lang::En).encode())
    } else {
        callback_button("English", Callback::SetSettingsLang(Lang::En).encode())
    };
    let kb = vec![
        vec![ru_button, en_button],
        vec![
            callback_button(
                lang.pick("Часовой пояс", "Timezone"),
                Callback::TimezonePicker.encode(),
            ),
            callback_button(
                lang.pick("Тихие часы", "Quiet hours"),
                Callback::EditQuietHours.encode(),
            ),
        ],
        vec![
            callback_button(
                lang.pick("Сменить токен", "Change token"),
                Callback::TokenHelp.encode(),
            ),
            pause_btn,
        ],
        vec![
            callback_button(
                lang.pick("Интервал подписок", "Subscription interval"),
                Callback::EditSubInterval.encode(),
            ),
            callback_button(
                lang.pick("Интервал трекера", "Tracker interval"),
                Callback::EditTrackInterval.encode(),
            ),
        ],
        vec![
            callback_button(
                lang.pick("Страниц трекера", "Tracker pages"),
                Callback::EditTrackPages.encode(),
            ),
            callback_button(
                lang.pick("Интервал бампера", "Bumper interval"),
                Callback::EditBumpInterval.encode(),
            ),
        ],
        vec![menu_btn(lang)],
    ];
    RenderedView::with_keyboard(html, keyboard(kb))
}

/// UTC offset selector.
#[must_use]
pub fn render_timezone_picker(current_offset: i64, lang: Lang) -> RenderedView {
    let mut html = format!(
        "<h3>{}</h3><p>{}: <b>{}</b></p><p>{}</p>",
        lang.pick("Часовой пояс", "Timezone"),
        lang.pick("Текущий", "Current"),
        format_utc_offset(current_offset),
        lang.pick(
            "Выберите смещение UTC. Время уведомлений и тихие часы будут в этом поясе.",
            "Choose the UTC offset. Notifications and quiet hours use it."
        )
    );
    let mut offsets: Vec<i64> = (-12..=14).map(|hours| hours * 60).collect();
    offsets.push(330);
    offsets.push(570);
    offsets.sort_unstable();
    offsets.dedup();
    let mut rows = Vec::new();
    for chunk in offsets.chunks(2) {
        let mut row = Vec::new();
        for offset in chunk {
            let label = format_utc_offset(*offset);
            let data = Callback::SetTimezone(*offset).encode();
            if *offset == current_offset {
                row.push(primary_callback_button(label, data));
            } else {
                row.push(callback_button(label, data));
            }
        }
        rows.push(row);
    }
    rows.push(vec![
        callback_button(lang.pick("Назад", "Back"), Callback::Settings.encode()),
        menu_btn(lang),
    ]);
    html.push_str(&format!("<p>{}</p>", format_utc_offset(current_offset)));
    RenderedView::with_keyboard(html, keyboard(rows))
}

/// Prompt asking for a new value of one runtime setting.
#[must_use]
pub fn render_setting_prompt(
    key: &str,
    settings: &RuntimeSettings,
    error: Option<&str>,
    lang: Lang,
) -> RenderedView {
    let (title, current, hint) = match key {
        crate::domain::settings::KEY_QUIET_HOURS => (
            lang.pick("Тихие часы", "Quiet hours"),
            settings
                .quiet_hours
                .map_or_else(|| "off".to_owned(), QuietHours::format),
            format!(
                "{} {}",
                lang.pick(
                    "Отправьте off или HH:MM-HH:MM, например 23:00-09:00. Время в поясе",
                    "Send off or HH:MM-HH:MM, e.g. 23:00-09:00. Times use"
                ),
                format_utc_offset(settings.utc_offset_min)
            ),
        ),
        crate::domain::settings::KEY_SUB_POLL_INTERVAL => (
            lang.pick("Интервал опроса подписок", "Subscription poll interval"),
            format!(
                "{} {}",
                settings.sub_poll_interval_sec,
                lang.pick("сек", "sec")
            ),
            lang.pick(
                "Отправьте число от 60 до 3600.",
                "Send a number from 60 to 3600.",
            )
            .to_owned(),
        ),
        crate::domain::settings::KEY_TRACK_INTERVAL => (
            lang.pick("Интервал опроса разделов", "Forum poll interval"),
            format!(
                "{} {}",
                settings.track_interval_sec,
                lang.pick("сек", "sec")
            ),
            lang.pick(
                "Отправьте число от 60 до 3600.",
                "Send a number from 60 to 3600.",
            )
            .to_owned(),
        ),
        crate::domain::settings::KEY_TRACK_PAGES => (
            lang.pick("Страниц на раздел", "Pages per forum"),
            settings.track_pages.to_string(),
            lang.pick("Отправьте число от 1 до 5.", "Send a number from 1 to 5.")
                .to_owned(),
        ),
        _ => (
            lang.pick("Проверка бампера", "Bumper check interval"),
            format!(
                "{} {}",
                settings.bump_poll_interval_sec,
                lang.pick("сек", "sec")
            ),
            lang.pick(
                "Отправьте число от 30 до 3600.",
                "Send a number from 30 to 3600.",
            )
            .to_owned(),
        ),
    };
    let mut html = format!(
        "<h3>{title}</h3><p>{}: <b>{}</b></p><p>{hint}</p>",
        lang.pick("Сейчас", "Current"),
        html_escape(&current),
    );
    if let Some(error) = error {
        html.push_str(&format!(
            "<p>{}: <code>{}</code></p>",
            lang.pick("Ошибка", "Error"),
            html_escape(error)
        ));
    }
    let kb = vec![vec![callback_button(
        lang.pick("Отмена", "Cancel"),
        Callback::CancelDialogue.encode(),
    )]];
    RenderedView::with_keyboard(html, keyboard(kb))
}

/// Auto-bump section hub.
#[must_use]
pub fn render_bump_hub(
    threads: &[BumpThreadView],
    now: i64,
    lang: Lang,
    offset_min: i64,
) -> RenderedView {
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
            fmt_datetime_tag(Some(next), offset_min)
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
pub fn render_bump_thread_detail(
    view: &BumpThreadView,
    now: i64,
    lang: Lang,
    offset_min: i64,
) -> RenderedView {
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
            format!(
                "<code>{}</code>",
                fmt_datetime_tag(view.last_bump_at, offset_min)
            ),
        ),
        (
            lang.pick("Следующий бамп", "Next bump"),
            format_cooldown(view, now, lang, offset_min),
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
    } else if view.enabled {
        actions.push(disabled_callback_button(
            lang.pick("Бампнуть сейчас", "Bump now"),
            Callback::BumpConfirm(view.thread_id).encode(),
        ));
    }
    if view.enabled {
        actions.push(callback_button(
            lang.pick("Выключить", "Disable"),
            Callback::SetBumpEnabled(view.thread_id, false).encode(),
        ));
    } else {
        actions.push(success_callback_button(
            lang.pick("Включить", "Enable"),
            Callback::SetBumpEnabled(view.thread_id, true).encode(),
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
        Callback::ForumDetail(forum_id),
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
        Callback::SubscriptionDetail(thread_id),
        lang,
    )
}

/// Service status view.
#[must_use]
pub fn render_status(data: &StatusData) -> RenderedView {
    let lang = data.settings.lang;
    let offset_min = data.settings.utc_offset_min;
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
            format!(
                "<code>{}</code>",
                fmt_datetime_tag(data.last_track_at, offset_min)
            ),
        ),
        (
            lang.pick("Опрос подписок", "Poller"),
            format!(
                "<code>{}</code>",
                fmt_datetime_tag(data.last_poll_at, offset_min)
            ),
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
        (
            lang.pick("Ошибка доставки", "Delivery error"),
            err(&data.last_notify_error),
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
pub fn render_thread_card(
    card: &ThreadCard,
    lang: Lang,
    offset_min: i64,
    now: i64,
) -> RenderedView {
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
            format!(
                "<code>{}</code>",
                fmt_datetime_tag(Some(info.post_date), offset_min)
            ),
        ),
        (
            lang.pick("Последний бамп", "Last bump"),
            format!(
                "<code>{}</code>",
                fmt_datetime_tag(Some(info.last_bump_date), offset_min)
            ),
        ),
        (
            lang.pick("Последний пост", "Last post"),
            format!(
                "<code>{}</code>",
                fmt_datetime_tag(Some(info.last_post_date), offset_min)
            ),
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
                Some(next) => format!("<code>{}</code>", fmt_datetime_tag(Some(next), offset_min)),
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
    if card.auto_bump && info.bump_can && info.bump_next_available.is_none_or(|next| next <= now) {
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
pub fn render_bump_confirm(info: &ThreadInfo, lang: Lang, offset_min: i64) -> RenderedView {
    let cooldown = if info.bump_can {
        lang.pick("бамп доступен", "bump is available").to_owned()
    } else if let Some(next) = info.bump_next_available {
        format!(
            "{} <code>{}</code>",
            lang.pick("доступен после", "available after"),
            fmt_datetime_tag(Some(next), offset_min)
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
        callback_button(
            lang.pick("Отмена", "Cancel"),
            Callback::BumpThread(info.thread_id).encode(),
        ),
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
            "<p>Выпустить или сменить токен: <a href=\"https://lolz.live/account/api\">lolz.live/account/api</a>. Инструкция также в разделе «Настройки».</p>",
        ],
        Lang::En => [
            "<p><code>LOLZ_API_TOKEN</code> lives only in <code>.env</code>, never in the database. Required scopes: <code>read</code>, <code>post</code>.</p>",
            "<p>Create or rotate it at <a href=\"https://lolz.live/account/api\">lolz.live/account/api</a>. Rotation steps are also in Settings.</p>",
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
    let mut html = html;
    html.push_str(match lang {
        Lang::Ru => "<p><tg-button type=\"copy_text\" text=\"lolz-bot check\">Копировать: проверка токена</tg-button> <tg-button type=\"copy_text\" text=\"systemctl restart lolz-bot.service\">Копировать: перезапуск</tg-button></p>",
        Lang::En => "<p><tg-button type=\"copy_text\" text=\"lolz-bot check\">Copy: token check</tg-button> <tg-button type=\"copy_text\" text=\"systemctl restart lolz-bot.service\">Copy: restart</tg-button></p>",
    });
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

/// Commands reference view with navigation.
#[must_use]
pub fn render_help_view(lang: Lang) -> RenderedView {
    RenderedView::with_keyboard(render_help(lang), keyboard(vec![vec![menu_btn(lang)]]))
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
            "<tr><td><code>/settings</code></td><td>интервалы, часовой пояс, тихие часы, язык</td></tr>",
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
            "<tr><td><code>/settings</code></td><td>intervals, timezone, quiet hours, language</td></tr>",
            "<tr><td><code>/lang [ru|en]</code></td><td>switch language (ru or en)</td></tr>",
            "<tr><td><code>/status</code></td><td>last poll times, queue size, errors</td></tr>",
            "<tr><td><code>/pause</code> / <code>/resume</code></td><td>pause or resume notifications</td></tr>",
            "</tbody></table>",
        ]
        .join(""),
    }
}
