use lolz_bot::bot::commands::{
    parse_command, BumpAction, Command, ForumAction, PmAction, SettingsAction,
};
use lolz_bot::domain::event::{EventPayload, PrivateMessagePreview, ReplyPreview};
use lolz_bot::domain::subscription::WatchEvents;
use lolz_bot::domain::thread::ThreadInfo;
use lolz_bot::lolz::models::{
    ConversationDto, ConversationLinksDto, ConversationMessageDto, ParticipantDto,
};
use lolz_bot::presentation::views::{
    render_bump_list, render_conversation, render_conversations, render_event, render_forums,
    render_help, render_menu, render_positions, render_recent_bumps, render_status,
    render_subscriptions, render_thread_card, render_top, BumpThreadView, MenuData, StatusData,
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
    assert_eq!(parse_command("/start@some_bot"), Some(Command::Menu));
    assert_eq!(parse_command("/status"), Some(Command::Status));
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
        parse_command("/whatever"),
        Some(Command::Unknown("whatever".to_owned()))
    );
}

#[test]
fn renders_own_bump_with_escaping_and_button() {
    let payload = EventPayload::OwnBump {
        thread_id: 10,
        title: "A <b>title</b>".to_owned(),
        view_url: "https://lolz.team/threads/10/".to_owned(),
        forum_id: 1039,
        bump_ts: 1_700_000_000,
        pos: Some(2),
        live_pos: Some(1),
        next_available_at: Some(1_700_064_000),
    };
    let view = render_event(&payload);
    assert!(view.text.contains("A &lt;b&gt;title&lt;/b&gt;"));
    assert!(view.text.contains("#2 (без закрепов: #1)"));
    let keyboard = view.keyboard.expect("keyboard");
    let first_row = keyboard.inline_keyboard.first().expect("row");
    let button = first_row.first().expect("button");
    assert_eq!(button.url.as_deref(), Some("https://lolz.team/threads/10/"));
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
        live_pos_after: 2,
        sticky: false,
        my_pos: Some(5),
        my_live_pos: Some(4),
        own: false,
    };
    let view = render_event(&payload);
    assert!(view.text.contains("раздел 1039"));
    assert!(view.text.contains("18ч 00м"));
    assert!(view.text.contains("← #8"));
    assert!(view.text.contains("Моя тема"));
}

#[test]
fn renders_single_and_digest_replies() {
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
    let single_view = render_event(&single);
    assert!(single_view.text.contains("hello &lt;world&gt;"));
    assert!(single_view.text.contains("carol"));

    let digest = EventPayload::NewReplies {
        thread_id: 5,
        title: "T".to_owned(),
        view_url: "u".to_owned(),
        posts: (1..=3)
            .map(|index| ReplyPreview {
                post_id: index,
                user_id: index,
                username: format!("user{index}"),
                post_date: 1_700_000_000,
                text: format!("msg {index}"),
            })
            .collect(),
    };
    let digest_view = render_event(&digest);
    assert!(digest_view.text.contains("Сообщений: <b>3</b>"));
    assert!(digest_view.text.contains("user3"));
}

#[test]
fn renders_new_thread_without_truncation() {
    let long_body = "Нужен Telegram-бот на Rust с SQLite.\n".repeat(16);
    let payload = EventPayload::NewThread {
        thread_id: 99,
        title: "Разработка Telegram-бота на Rust для автоматизации форума без обрезки заголовка"
            .to_owned(),
        view_url: "https://lolz.team/threads/99/".to_owned(),
        forum_id: 910,
        forum_title: "Поиск исполнителей".to_owned(),
        user_id: 12,
        username: "client".to_owned(),
        created_at: 1_700_000_000,
        text: long_body,
    };
    let view = render_event(&payload);
    assert!(view.text.contains("Новая тема · Поиск исполнителей"));
    assert!(view
        .text
        .contains("автоматизации форума без обрезки заголовка"));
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
    let view = render_event(&payload);
    assert!(view.text.contains("Тема поднята"));
    assert!(view.text.contains("eve"));
    assert!(view.text.contains("раздел 733"));
}

fn sample_menu() -> MenuData {
    MenuData {
        paused: false,
        subscriptions: 2,
        forums: 1,
        pending_events: 0,
        bump_threads: vec![BumpThreadView {
            thread_id: 10,
            title: "My thread with a full readable title without cutting it".to_owned(),
            view_url: "https://lolz.team/threads/10/".to_owned(),
            forum_id: 1039,
            pos: Some(3),
            live_pos: Some(2),
            last_bump_at: Some(1_700_000_000),
            next_available_at: Some(1_700_064_000),
            last_error: None,
        }],
        default_forum: Some(1039),
        last_poll_at: Some(1_700_000_000),
        last_track_at: Some(1_700_000_000),
        last_error: None,
    }
}

#[test]
fn renders_menu_and_positions() {
    let now = 1_700_000_000;
    let menu = render_menu(&sample_menu(), now);
    assert!(menu.text.contains("работает"));
    assert!(menu
        .text
        .contains("My thread with a full readable title without cutting it"));
    assert!(menu.text.contains("https://lolz.team/threads/10/"));
    let keyboard = menu.keyboard.expect("keyboard");
    assert!(keyboard.inline_keyboard.len() >= 4);

    let positions = render_positions(&sample_menu(), now);
    assert!(positions
        .text
        .contains("Позиция: <b>#3 (без закрепов: #2)</b>"));
}

#[test]
fn renders_analytics_views() {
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
    );
    assert!(top.text.contains("Free dev (1039)"));
    assert!(top.text.contains("bob"));
    assert!(top.text.contains("18ч 00м"));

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
    );
    assert!(recent.text.contains("bob"));
    assert!(recent.text.contains("#1←#4"));
}

#[test]
fn renders_lists_and_status() {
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
    assert!(render_subscriptions(&subs).text.contains("ответы и бампы"));

    let forums = vec![TrackedForum {
        forum_id: 1039,
        title: "Free dev".to_owned(),
        alert_mode: "above".to_owned(),
        alert_new: 1,
        added_at: 1,
    }];
    let forums_view = render_forums(&forums);
    assert!(forums_view.text.contains("выше меня"));
    assert!(forums_view.text.contains("новые темы: <b>вкл</b>"));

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
    assert!(render_bump_list(&bumps, 100).text.contains("проверяется"));

    let status = render_status(&StatusData {
        settings: RuntimeSettings::default(),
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
        last_pm_at: None,
        last_pm_error: Some("pm boom".to_owned()),
        pm_alerts: true,
    });
    assert!(status.text.contains("boom"));
    assert!(status.text.contains("pm boom"));
    assert!(render_help().contains("/watch"));
    assert!(render_help().contains("/pm reply"));
}

#[test]
fn renders_thread_card_with_actions() {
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
        auto_bump: true,
        pos: Some(2),
        live_pos: Some(2),
    };
    let view = render_thread_card(&card);
    assert!(view.text.contains("Card"));
    assert!(view.text.contains("открыта"));
    assert!(view.text.contains("Подписка: ответы и бампы"));
    let keyboard = view.keyboard.expect("keyboard");
    assert!(keyboard.inline_keyboard.len() >= 3);
}

#[test]
fn parses_pm_commands() {
    assert_eq!(parse_command("/pm"), Some(Command::Pm(PmAction::List)));
    assert_eq!(
        parse_command("/pm show 42"),
        Some(Command::Pm(PmAction::Show("42".to_owned())))
    );
    assert_eq!(
        parse_command("/pm read 42"),
        Some(Command::Pm(PmAction::Read("42".to_owned())))
    );
    assert_eq!(
        parse_command("/pm reply 42 привет  мир\nвторая строка"),
        Some(Command::Pm(PmAction::Reply {
            conversation_id: "42".to_owned(),
            text: "привет  мир\nвторая строка".to_owned(),
        }))
    );
    assert_eq!(
        parse_command("/pm start @buyer Нужен бот"),
        Some(Command::Pm(PmAction::Start {
            recipient: "@buyer".to_owned(),
            text: "Нужен бот".to_owned(),
        }))
    );
    assert!(matches!(
        parse_command("/pm reply 42"),
        Some(Command::Invalid(_))
    ));
    assert!(matches!(
        parse_command("/pm start @buyer"),
        Some(Command::Invalid(_))
    ));
    assert!(matches!(
        parse_command("/pm unknown"),
        Some(Command::Invalid(_))
    ));
}

fn sample_conversation() -> ConversationDto {
    ConversationDto {
        conversation_id: 123,
        conversation_title: "Сделка <b>".to_owned(),
        is_group: 0,
        is_unread: 1,
        conversation_message_count: 7,
        conversation_update_date: 1_700_000_000,
        recipient: Some(ParticipantDto {
            user_id: 9,
            username: "buyer".to_owned(),
        }),
        links: ConversationLinksDto {
            permalink: "https://lolz.team/conversations/123/".to_owned(),
            ..ConversationLinksDto::default()
        },
        ..ConversationDto::default()
    }
}

fn sample_message(id: i64, text: &str) -> ConversationMessageDto {
    ConversationMessageDto {
        message_id: id,
        conversation_id: 123,
        creator_user_id: 9,
        creator_username: "buyer".to_owned(),
        message_create_date: 1_700_000_000,
        message_is_unread: 1,
        message_body_plain_text: text.to_owned(),
        ..ConversationMessageDto::default()
    }
}

#[test]
fn renders_conversation_list_and_messages() {
    let list = render_conversations(&[sample_conversation()]);
    assert!(list.text.contains("Сделка &lt;b&gt;"));
    assert!(list.text.contains("непрочитано"));
    assert!(list.text.contains("123"));
    let empty = render_conversations(&[]);
    assert!(empty.text.contains("Диалогов нет"));

    let messages: Vec<ConversationMessageDto> = (1..=12)
        .map(|id| sample_message(id, &format!("сообщение {id}\n{}", "x".repeat(500))))
        .collect();
    let view = render_conversation(&sample_conversation(), &messages);
    assert!(view.text.contains("Сделка &lt;b&gt;"));
    assert!(view.text.contains("сообщение 12"));
    assert!(view.text.contains("/pm reply 123"));
    assert!(
        view.text.chars().count() <= 4096,
        "conversation view too long: {}",
        view.text.chars().count()
    );
}

#[test]
fn renders_private_message_events() {
    let single = EventPayload::NewPrivateMessages {
        conversation_id: 123,
        title: "Сделка".to_owned(),
        view_url: "https://lolz.team/conversations/123/".to_owned(),
        is_group: false,
        messages: vec![PrivateMessagePreview {
            message_id: 10,
            user_id: 9,
            username: "buyer".to_owned(),
            created_at: 1_700_000_000,
            text: "Привет <script>".to_owned(),
        }],
    };
    let view = render_event(&single);
    assert!(view.text.contains("Диалог 123"));
    assert!(view.text.contains("Привет &lt;script&gt;"));
    let keyboard = view.keyboard.expect("keyboard");
    assert_eq!(
        keyboard
            .inline_keyboard
            .first()
            .and_then(|row| row.first())
            .and_then(|button| button.url.as_deref()),
        Some("https://lolz.team/conversations/123/")
    );

    let digest = EventPayload::NewPrivateMessages {
        conversation_id: 123,
        title: "Сделка".to_owned(),
        view_url: "https://lolz.team/conversations/123/".to_owned(),
        is_group: true,
        messages: (1..=10)
            .map(|id| PrivateMessagePreview {
                message_id: id,
                user_id: 9,
                username: "buyer".to_owned(),
                created_at: 1_700_000_000,
                text: "y".repeat(1_500),
            })
            .collect(),
    };
    let digest_view = render_event(&digest);
    assert!(digest_view.text.contains("Беседа 123"));
    assert!(digest_view.text.contains("Сообщений: <b>10</b>"));
    assert!(
        digest_view.text.chars().count() <= 4096,
        "pm digest too long: {}",
        digest_view.text.chars().count()
    );
}

#[test]
fn reply_digest_stays_within_telegram_message_limit() {
    let payload = EventPayload::NewReplies {
        thread_id: 5,
        title: "T".to_owned(),
        view_url: "https://lolz.team/threads/5/".to_owned(),
        posts: (1..=10)
            .map(|index| ReplyPreview {
                post_id: index,
                user_id: 1,
                username: "user".to_owned(),
                post_date: 1_700_000_000,
                text: "z".repeat(1_500),
            })
            .collect(),
    };
    let view = render_event(&payload);
    assert!(
        view.text.chars().count() <= 4096,
        "reply digest too long: {}",
        view.text.chars().count()
    );
}
