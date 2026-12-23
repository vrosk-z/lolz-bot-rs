use frankenstein::types::ButtonStyle;
use lolz_bot::bot::commands::{parse_command, BumpAction, Command, ForumAction, SettingsAction};
use lolz_bot::domain::event::{EventPayload, ReplyPreview};
use lolz_bot::domain::i18n::Lang;
use lolz_bot::domain::subscription::WatchEvents;
use lolz_bot::domain::thread::ThreadInfo;
use lolz_bot::presentation::views::{
    render_bump_add_prompt, render_bump_confirm, render_bump_hub, render_bump_thread_detail,
    render_bump_threads_list, render_event, render_forum_detail, render_forum_list, render_forums,
    render_help, render_help_view, render_menu, render_onboarding, render_recent_bumps,
    render_remove_bump_confirm, render_remove_forum_confirm, render_setting_prompt,
    render_settings, render_status, render_subscription_detail, render_subscription_list,
    render_subscriptions, render_thread_card, render_timezone_picker, render_token_help,
    render_token_memo, render_top, render_unwatch_confirm, BumpThreadView, MenuData, StatusData,
    SubscriptionView, ThreadCard,
};
use lolz_bot::storage::analytics::{RecentBump, TopBumper};
use lolz_bot::storage::bump_threads::BumpThread;
use lolz_bot::storage::forums::TrackedForum;
use lolz_bot::storage::settings::RuntimeSettings;
use lolz_bot::storage::subscriptions::Subscription;
use lolz_bot::storage::threads::ThreadRecord;

#[test]
fn parses_slash_commands() {
    assert_eq!(parse_command("/menu"), Some(Command::Menu));
    assert_eq!(parse_command("/start@some_bot"), Some(Command::Start));
    assert_eq!(parse_command("/status"), Some(Command::Status));
    assert_eq!(parse_command("/lang"), Some(Command::Lang(None)));
    assert_eq!(
        parse_command("/lang en"),
        Some(Command::Lang(Some("en".to_owned())))
    );
    assert_eq!(parse_command("plain text"), None);
    assert_eq!(
        parse_command("/watch https://lolz.team/threads/10/ replies"),
        Some(Command::Watch {
            reference: "https://lolz.team/threads/10/".to_owned(),
            events: Some("replies".to_owned()),
        })
    );
    assert_eq!(
        parse_command("/forums alert 1039 all"),
        Some(Command::Forums(ForumAction::Alert {
            forum_id: "1039".to_owned(),
            mode: "all".to_owned(),
        }))
    );
    assert_eq!(
        parse_command("/forums new 910 on"),
        Some(Command::Forums(ForumAction::New {
            forum_id: "910".to_owned(),
            enabled: "on".to_owned(),
        }))
    );
    assert_eq!(
        parse_command("/forums add 1039"),
        Some(Command::Forums(ForumAction::Add("1039".to_owned())))
    );
    assert_eq!(
        parse_command("/bump now 42"),
        Some(Command::Bump(BumpAction::Now("42".to_owned())))
    );
    assert_eq!(
        parse_command("/settings set quiet_hours 23:00-09:00"),
        Some(Command::Settings(SettingsAction::Set {
            key: "quiet_hours".to_owned(),
            value: "23:00-09:00".to_owned(),
        }))
    );
    assert_eq!(
        parse_command("/top 1039"),
        Some(Command::Top(Some("1039".to_owned())))
    );
    assert!(matches!(
        parse_command("/thread"),
        Some(Command::Invalid(_))
    ));
    assert!(matches!(
        parse_command("/top abc"),
        Some(Command::Invalid(_))
    ));
    assert_eq!(
        parse_command("/pm"),
        Some(Command::Unknown("pm".to_owned()))
    );
}

#[test]
fn renders_own_bump_with_escaping_and_primary_button() {
    let payload = EventPayload::OwnBump {
        thread_id: 10,
        title: "A <b>title</b>".to_owned(),
        view_url: "https://lolz.team/threads/10/".to_owned(),
        forum_id: 1039,
        bump_ts: 1_700_000_000,
        pos: Some(18),
        pos_before: Some(78),
        next_available_at: Some(1_700_064_000),
    };
    let view = render_event(&payload, Lang::Ru, 180);
    assert!(view.text.contains("A &lt;b&gt;title&lt;/b&gt;"));
    assert!(view.text.contains("#18 ← #78"));
    assert!(!view.text.contains("без закрепов"));
    assert!(view.text.contains("<table>"));
    let keyboard = view.keyboard.expect("keyboard");
    let button = keyboard
        .inline_keyboard
        .first()
        .expect("row")
        .first()
        .expect("button");
    assert_eq!(button.url.as_deref(), Some("https://lolz.team/threads/10/"));
    assert_eq!(button.style, Some(ButtonStyle::Primary));
    let menu_button = keyboard
        .inline_keyboard
        .first()
        .expect("row")
        .get(1)
        .expect("menu button");
    assert_eq!(menu_button.callback_data.as_deref(), Some("menu"));

    let en = render_event(&payload, Lang::En, 180);
    assert!(en.text.contains("Thread bumped"));
    assert!(en.text.contains("#18 ← #78"));
    assert!(!en.text.contains("non-sticky"));

    let unchanged = EventPayload::OwnBump {
        thread_id: 10,
        title: "T".to_owned(),
        view_url: "https://lolz.team/threads/10/".to_owned(),
        forum_id: 1039,
        bump_ts: 1_700_000_000,
        pos: Some(18),
        pos_before: Some(18),
        next_available_at: None,
    };
    assert!(render_event(&unchanged, Lang::Ru, 180)
        .text
        .contains("<b>#18</b>"));
    let unknown = EventPayload::OwnBump {
        thread_id: 10,
        title: "T".to_owned(),
        view_url: "https://lolz.team/threads/10/".to_owned(),
        forum_id: 1039,
        bump_ts: 1_700_000_000,
        pos: None,
        pos_before: Some(78),
        next_available_at: None,
    };
    assert!(render_event(&unknown, Lang::Ru, 180)
        .text
        .contains("<b>не определена</b>"));
}

#[test]
fn renders_detected_bump_interval_and_position() {
    let payload = EventPayload::DetectedBump {
        thread_id: 11,
        title: "Thread".to_owned(),
        view_url: "https://lolz.team/threads/11/".to_owned(),
        forum_id: 1039,
        user_id: 7,
        username: "bob".to_owned(),
        bump_ts: 1_700_000_000,
        interval_sec: Some(18 * 3600),
        pos_before: Some(8),
        pos_after: 2,
        my_pos: Some(5),
        own: false,
    };
    let view = render_event(&payload, Lang::Ru, 180);
    assert!(view.text.contains("1039"));
    assert!(view.text.contains("18ч 00м"));
    assert!(view.text.contains("#2 ← #8"));
    assert!(!view.text.contains("без закрепов"));
    assert!(!view.text.contains("закреп"));
    assert!(view.text.contains("Моя тема"));
}

#[test]
fn renders_single_and_digest_replies_with_details() {
    let single = EventPayload::NewReplies {
        thread_id: 5,
        title: "T".to_owned(),
        view_url: "u".to_owned(),
        posts: vec![ReplyPreview {
            post_id: 1,
            user_id: 2,
            username: "carol".to_owned(),
            post_date: 1_700_000_000,
            text: "hello <world>".to_owned(),
        }],
    };
    let single_view = render_event(&single, Lang::Ru, 180);
    assert!(single_view.text.contains("hello &lt;world&gt;"));
    assert!(single_view.text.contains("carol"));

    let digest = EventPayload::NewReplies {
        thread_id: 5,
        title: "T".to_owned(),
        view_url: "u".to_owned(),
        posts: (1..=6)
            .map(|index| ReplyPreview {
                post_id: index,
                user_id: index,
                username: format!("user{index}"),
                post_date: 1_700_000_000,
                text: format!("msg {index}"),
            })
            .collect(),
    };
    let digest_view = render_event(&digest, Lang::En, 180);
    assert!(digest_view.text.contains("Messages: <b>6</b>"));
    assert!(digest_view.text.contains("<details><summary>"));
    assert!(digest_view.text.contains("user6"));
    assert!(digest_view.text.contains("user1"));
}

#[test]
fn renders_new_thread_with_collapsible_details() {
    let long_body = "Нужен Telegram-бот на Rust с SQLite.\n".repeat(16);
    let payload = EventPayload::NewThread {
        thread_id: 99,
        title: "Разработка Telegram-бота на Rust для автоматизации форума".to_owned(),
        view_url: "https://lolz.team/threads/99/".to_owned(),
        forum_id: 910,
        forum_title: "Поиск исполнителей".to_owned(),
        user_id: 12,
        username: "client".to_owned(),
        created_at: 1_700_000_000,
        text: long_body,
    };
    let view = render_event(&payload, Lang::Ru, 180);
    assert!(view.text.contains("Новая тема · Поиск исполнителей"));
    assert!(view.text.contains("<blockquote expandable>"));
    assert!(view.text.contains("client"));
}

#[test]
fn renders_thread_bumped_event() {
    let payload = EventPayload::ThreadBumped {
        thread_id: 9,
        title: "Watched".to_owned(),
        view_url: "https://lolz.team/threads/9/".to_owned(),
        forum_id: 733,
        user_id: 3,
        username: "eve".to_owned(),
        bump_ts: 1_700_000_000,
    };
    let view = render_event(&payload, Lang::En, 180);
    assert!(view.text.contains("Thread bumped"));
    assert!(view.text.contains("eve"));
    assert!(view.text.contains("733"));
}

fn sample_menu(lang: Lang, paused: bool) -> MenuData {
    MenuData {
        paused,
        lang,
        subscriptions: 2,
        forums: 1,
        bump_threads: vec![BumpThreadView {
            thread_id: 10,
            title: "My thread title".to_owned(),
            view_url: "https://lolz.team/threads/10/".to_owned(),
            forum_id: 1039,
            pos: Some(3),
            enabled: true,
            last_bump_at: Some(1_700_000_000),
            next_available_at: Some(1_700_064_000),
            last_error: None,
        }],
    }
}

#[test]
fn renders_menu_in_both_languages() {
    let now = 1_700_000_000;
    let menu_ru = render_menu(&sample_menu(Lang::Ru, false), now);
    assert!(menu_ru.text.contains("работает"));
    assert!(menu_ru.text.contains("Разделы"));
    assert!(!menu_ru.text.contains("MSK"));
    assert!(!menu_ru.text.contains(" (~"));
    let menu_en = render_menu(&sample_menu(Lang::En, true), now);
    assert!(menu_en.text.contains("paused"));
    let kb = menu_en.keyboard.expect("keyboard");
    let last_row = kb.inline_keyboard.last().expect("last row");
    assert_eq!(last_row[0].style, Some(ButtonStyle::Success));
    assert_eq!(last_row[1].callback_data.as_deref(), Some("menu"));
    assert!(kb
        .inline_keyboard
        .iter()
        .flatten()
        .any(|btn| btn.callback_data.as_deref() == Some("help")));

    assert!(!menu_ru.text.contains("без закрепов"));
    assert!(!menu_ru.text.contains("tg-time"));
    assert!(!menu_ru.text.contains("<tbody>"));
}

#[test]
fn renders_analytics_tables() {
    let forums = vec![TrackedForum {
        forum_id: 1039,
        title: "Free dev".to_owned(),
        alert_mode: "off".to_owned(),
        alert_new: 0,
        added_at: 1,
    }];
    let top = render_top(
        1039,
        &forums,
        &[TopBumper {
            user_id: 7,
            username: "bob".to_owned(),
            bump_count: 4,
            min_interval_sec: Some(18 * 3600),
            avg_interval_sec: Some(19.0 * 3600.0),
            last_bump_ts: 1_700_000_000,
            best_pos: Some(1),
        }],
        7,
        Lang::En,
        180,
    );
    assert!(top.text.contains("<table compact striped>"));
    assert!(top.text.contains("Free dev (1039)"));
    assert!(top.text.contains("18h 00m"));
    assert!(!top.text.contains("~18h"));
    assert!(!top.text.contains("MSK"));

    let recent = render_recent_bumps(
        1039,
        &forums,
        &[RecentBump {
            thread_id: 1,
            user_id: 7,
            username: "bob".to_owned(),
            bump_ts: 1_700_000_000,
            interval_sec: Some(12 * 3600),
            pos_before: Some(4),
            pos_after: 1,
            live_pos_after: 1,
            sticky: 0,
            title: "T".to_owned(),
        }],
        Lang::Ru,
        180,
    );
    assert!(recent.text.contains("#1 ← #4"));
    assert!(!recent.text.contains("~12h"));
    assert!(!recent.text.contains("MSK"));
}

#[test]
fn destructive_actions_render_confirmation_with_cancel() {
    let bump_confirm = render_remove_bump_confirm(Some("My thread"), 101, Lang::Ru);
    assert!(bump_confirm.text.contains("Убрать тему «My thread» (101)"));
    let kb = bump_confirm.keyboard.expect("kb");
    assert_eq!(
        kb.inline_keyboard[0][0].callback_data.as_deref(),
        Some("bdel_ok:101")
    );
    assert_eq!(kb.inline_keyboard[0][0].style, Some(ButtonStyle::Danger));
    assert_eq!(
        kb.inline_keyboard[0][1].callback_data.as_deref(),
        Some("bthreads")
    );

    let forum_confirm = render_remove_forum_confirm(None, 1039, Lang::En);
    assert!(forum_confirm.text.contains("forum 1039"));
    assert_eq!(
        forum_confirm.keyboard.expect("kb").inline_keyboard[0][0]
            .callback_data
            .as_deref(),
        Some("fdel_ok:1039")
    );

    let unwatch = render_unwatch_confirm(Some("Thread"), 55, Lang::En);
    assert!(unwatch.text.contains("Unwatch thread «Thread»"));
    assert_eq!(
        unwatch.keyboard.expect("kb").inline_keyboard[0][1]
            .callback_data
            .as_deref(),
        Some("sub:55")
    );
}

#[test]
fn renders_lists_status_and_styled_actions() {
    let subs = vec![SubscriptionView {
        subscription: Subscription {
            thread_id: 10,
            watch_replies: 1,
            watch_bumps: 1,
            cursor_post_id: 1,
            cursor_bump_ts: 1,
            created_at: 1,
            last_polled_at: None,
        },
        title: "Thread".to_owned(),
        view_url: "https://lolz.team/threads/10/".to_owned(),
    }];
    let subs_hub = render_subscriptions(&subs, Lang::Ru);
    assert!(subs_hub.text.contains("<b>1</b>"));
    let subs_list = render_subscription_list(&subs, Lang::Ru);
    assert!(subs_list.text.contains("Список подписок"));
    let subs_detail = render_subscription_detail(&subs[0], 180, Lang::Ru);
    assert!(subs_detail.text.contains("ответы и бампы"));
    assert_eq!(
        subs_detail.keyboard.expect("kb").inline_keyboard[2][0].style,
        Some(ButtonStyle::Danger)
    );

    let forums = vec![TrackedForum {
        forum_id: 1039,
        title: "Free dev".to_owned(),
        alert_mode: "above".to_owned(),
        alert_new: 1,
        added_at: 1,
    }];
    let forums_hub = render_forums(&forums, Lang::Ru);
    assert!(forums_hub.text.contains("<b>1</b>"));
    let forum_list = render_forum_list(&forums, Lang::Ru);
    assert!(
        forum_list.keyboard.expect("list keyboard").inline_keyboard[0][0]
            .text
            .contains("Free dev")
    );
    let forums_view = render_forum_detail(&forums[0], Lang::Ru);
    assert!(forums_view.text.contains("выше меня"));
    let kb = forums_view.keyboard.expect("kb");
    assert_eq!(kb.inline_keyboard[2][0].style, Some(ButtonStyle::Danger));
    assert_eq!(
        kb.inline_keyboard[2][0].callback_data.as_deref(),
        Some("fdel:1039")
    );

    let bumps = vec![BumpThreadView::from_parts(
        &BumpThread {
            thread_id: 10,
            enabled: 1,
            added_at: 1,
            last_bump_at: None,
            next_available_at: None,
            last_checked_at: None,
            last_error: None,
            error_attempts: 0,
        },
        Some(&ThreadRecord {
            thread_id: 10,
            forum_id: 1039,
            author_id: 1,
            author_name: "a".to_owned(),
            title: "My thread".to_owned(),
            view_url: "u".to_owned(),
            sticky: 0,
            last_bump_date: 0,
            last_post_id: 0,
            last_post_date: 0,
            reply_count: 0,
            view_count: 0,
            pos: None,
            live_pos: None,
            first_seen_at: 1,
            updated_at: 1,
        }),
    )];
    assert!(render_bump_thread_detail(&bumps[0], 100, Lang::En, 180)
        .text
        .contains("checking"));
    assert!(render_bump_threads_list(&bumps, Lang::En)
        .text
        .contains("Auto-bump threads"));
    assert!(render_bump_hub(&bumps, 100, Lang::En, 180)
        .text
        .contains("<b>1</b>"));
    let prompt = render_bump_add_prompt(Lang::Ru);
    assert!(prompt.text.contains("Отправьте ссылку или ID темы"));
    assert_eq!(
        prompt.keyboard.expect("kb").inline_keyboard[0][0]
            .callback_data
            .as_deref(),
        Some("dlgcancel:badd")
    );

    let status = render_status(&StatusData {
        settings: RuntimeSettings {
            lang: Lang::En,
            ..RuntimeSettings::default()
        },
        subscriptions: 1,
        forums: 1,
        bump_threads: 1,
        pending_events: 0,
        tg_offset: 5,
        last_poll_at: None,
        last_track_at: None,
        last_poll_error: Some("boom".to_owned()),
        last_track_error: None,
        last_bump_error: None,
        last_notify_error: None,
    });
    assert!(status.text.contains("boom"));
    assert!(status.text.contains("Status"));
    assert!(render_help(Lang::Ru).contains("/lang"));
    assert!(render_help(Lang::En).contains("switch language"));
}

#[test]
fn renders_thread_card_and_bump_confirm_styles() {
    let info = ThreadInfo {
        thread_id: 10,
        forum_id: 1039,
        author_id: 7,
        author_name: "bob".to_owned(),
        title: "Card".to_owned(),
        view_url: "https://lolz.team/threads/10/".to_owned(),
        sticky: false,
        is_open: true,
        post_date: 1_700_000_000,
        last_bump_date: 1_700_000_100,
        last_post_id: 5,
        last_post_date: 1_700_000_100,
        reply_count: 2,
        view_count: 100,
        bump_can: true,
        bump_next_available: None,
        bump_error: None,
    };
    let card = ThreadCard {
        info: info.clone(),
        watched: Some(WatchEvents::ALL),
        forum_tracked: true,
        auto_bump: true,
        pos: Some(2),
    };
    let view = render_thread_card(&card, Lang::Ru, 180, 1_700_000_100);
    let kb = view.keyboard.expect("keyboard");
    assert_eq!(kb.inline_keyboard[0][0].style, Some(ButtonStyle::Primary));
    assert_eq!(kb.inline_keyboard[1][0].style, Some(ButtonStyle::Danger));
    assert_eq!(kb.inline_keyboard[1][1].style, Some(ButtonStyle::Primary));

    let confirm = render_bump_confirm(&info, Lang::En, 180);
    assert_eq!(
        confirm.keyboard.expect("kb").inline_keyboard[0][0].style,
        Some(ButtonStyle::Success)
    );
}

#[test]
fn escaped_html_heavy_events_stay_within_rich_message_limit() {
    let payload = EventPayload::NewThread {
        thread_id: 99,
        title: "A & B <C>".to_owned(),
        view_url: "https://lolz.team/threads/99/".to_owned(),
        forum_id: 910,
        forum_title: "Forum".to_owned(),
        user_id: 1,
        username: "user".to_owned(),
        created_at: 1_700_000_000,
        text: "<&>".repeat(4_000),
    };
    let view = render_event(&payload, Lang::Ru, 180);
    assert!(view.text.encode_utf16().count() <= 32_768);
    assert!(view.text.contains("…"));
}

#[test]
fn onboarding_and_token_help_views_render_expected_controls() {
    let onboarding = render_onboarding();
    assert!(onboarding.text.contains("Выберите язык интерфейса"));
    assert!(!onboarding.text.contains("LOLZ_API_TOKEN"));
    let kb = onboarding.keyboard.expect("onboarding keyboard");
    assert_eq!(kb.inline_keyboard[0][0].text, "Русский");
    assert_eq!(kb.inline_keyboard[0][1].text, "English");
    assert_eq!(
        kb.inline_keyboard[0][0].callback_data.as_deref(),
        Some("lang:ru")
    );

    let memo_ru = render_token_memo(Lang::Ru);
    assert!(memo_ru.text.contains("LOLZ_API_TOKEN"));
    assert!(memo_ru.text.contains("lolz.live/account/api"));
    let memo_kb = memo_ru.keyboard.expect("memo keyboard");
    assert_eq!(memo_kb.inline_keyboard[0][0].text, "Я понял");
    assert_eq!(
        memo_kb.inline_keyboard[0][0].callback_data.as_deref(),
        Some("onboard:ok")
    );
    let memo_en = render_token_memo(Lang::En);
    assert!(memo_en.text.contains("lives only in"));
    assert_eq!(
        memo_en.keyboard.expect("memo keyboard").inline_keyboard[0][0].text,
        "Got it"
    );

    let ru = render_token_help(Lang::Ru);
    assert!(ru.text.contains("lolz-bot check"));
    let en = render_token_help(Lang::En);
    assert!(en.text.contains("not stored in SQLite"));
    let settings = render_settings(&RuntimeSettings::default());
    assert!(settings.text.contains("UTC+03:00"));
    let skb = settings.keyboard.expect("settings keyboard");
    assert!(skb
        .inline_keyboard
        .iter()
        .flatten()
        .any(|btn| btn.callback_data.as_deref() == Some("tokhelp")));
    assert!(skb
        .inline_keyboard
        .iter()
        .flatten()
        .any(|btn| btn.callback_data.as_deref() == Some("tzlist")));

    let picker = render_timezone_picker(180, Lang::Ru);
    assert!(picker.text.contains("UTC+03:00"));
    let pkb = picker.keyboard.expect("picker keyboard");
    assert!(pkb
        .inline_keyboard
        .iter()
        .flatten()
        .any(|btn| btn.callback_data.as_deref() == Some("tz:-300")));
    let prompt = render_setting_prompt(
        lolz_bot::domain::settings::KEY_QUIET_HOURS,
        &RuntimeSettings::default(),
        Some("ошибка"),
        Lang::Ru,
    );
    assert!(prompt.text.contains("23:00-09:00"));
    assert!(prompt.text.contains("UTC+03:00"));
    assert!(prompt.text.contains("ошибка"));

    let help = render_help_view(Lang::Ru);
    assert!(help.text.contains("/menu"));
    assert_eq!(
        help.keyboard.expect("kb").inline_keyboard[0][0]
            .callback_data
            .as_deref(),
        Some("menu")
    );
}

#[test]
fn rich_markup_uses_plain_configured_times_and_escaped_labels() {
    let payload = EventPayload::OwnBump {
        thread_id: 10,
        title: "T".to_owned(),
        view_url: "https://lolz.team/threads/10/".to_owned(),
        forum_id: 1039,
        bump_ts: 1_700_000_000,
        pos: Some(2),
        pos_before: Some(5),
        next_available_at: Some(1_700_064_000),
    };
    let view = render_event(&payload, Lang::En, 180);
    assert!(!view.text.contains("<tg-time"), "tg-time must be gone");
    assert!(
        view.text.contains("15.11 01:13"),
        "offset time missing: {}",
        view.text
    );
    assert!(view.text.contains("<table>"));
    assert!(!view.text.contains("<tbody>"));

    let empty_forum = EventPayload::NewThread {
        thread_id: 99,
        title: "A & B".to_owned(),
        view_url: "https://lolz.team/threads/99/".to_owned(),
        forum_id: 910,
        forum_title: String::new(),
        user_id: 1,
        username: "u".to_owned(),
        created_at: 1_700_000_000,
        text: String::new(),
    };
    let new_view = render_event(&empty_forum, Lang::En, 180);
    assert!(new_view.text.contains("Forum 910"), "{}", new_view.text);
    assert!(!new_view.text.contains("раздел"));
    assert!(new_view.text.contains("A &amp; B"));

    let sub = SubscriptionView {
        subscription: Subscription {
            thread_id: 10,
            watch_replies: 1,
            watch_bumps: 1,
            cursor_post_id: 1,
            cursor_bump_ts: 1,
            created_at: 1_700_000_000,
            last_polled_at: None,
        },
        title: "Thread".to_owned(),
        view_url: "https://lolz.team/threads/10/".to_owned(),
    };
    let detail = render_subscription_detail(&sub, 180, Lang::En);
    assert!(detail.text.contains("replies and bumps"));
    assert!(!detail.text.contains("replies & bumps"));
    let card = ThreadCard {
        info: ThreadInfo {
            thread_id: 10,
            forum_id: 1039,
            author_id: 7,
            author_name: "bob".to_owned(),
            title: "Card".to_owned(),
            view_url: "https://lolz.team/threads/10/".to_owned(),
            sticky: false,
            is_open: true,
            post_date: 1_700_000_000,
            last_bump_date: 1_700_000_100,
            last_post_id: 5,
            last_post_date: 1_700_000_100,
            reply_count: 2,
            view_count: 100,
            bump_can: true,
            bump_next_available: None,
            bump_error: None,
        },
        watched: Some(WatchEvents::ALL),
        forum_tracked: true,
        auto_bump: false,
        pos: Some(2),
    };
    let card_view = render_thread_card(&card, Lang::En, 180, 1_700_000_100);
    assert!(card_view.text.contains("replies and bumps"));
}
