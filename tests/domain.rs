use lolz_bot::domain::bump::{bump_error_backoff, is_bump_due};
use lolz_bot::domain::callback::Callback;
use lolz_bot::domain::event::{EventPayload, PrivateMessagePreview, ReplyPreview};
use lolz_bot::domain::settings::{
    normalize_setting, parse_watch_events_or_all, AlertMode, QuietHours, KEY_PM_ALERTS,
    KEY_PM_POLL_INTERVAL, KEY_QUIET_HOURS, KEY_SUB_POLL_INTERVAL, KEY_TRACK_PAGES,
};
use lolz_bot::domain::subscription::WatchEvents;
use lolz_bot::domain::text::{
    format_duration_ru, guess_cooldown_label, html_attr_escape, html_escape, snippet,
    truncate_chars,
};
use lolz_bot::domain::thread_ref::{canonical_thread_url, parse_thread_ref, ThreadRefError};
use lolz_bot::domain::ThreadId;
use proptest::prelude::*;

#[test]
fn parses_bare_ids_and_forum_urls() {
    let cases = [
        ("10522185", 10522185),
        ("  https://lolz.team/threads/10522185/  ", 10522185),
        ("https://lolz.team/threads/10522185", 10522185),
        ("http://lolz.live/threads/10522185/page-2", 10522185),
        ("lolz.guru/threads/10522185/", 10522185),
        ("https://lolz.team/threads/some-slug.10522185/", 10522185),
        ("https://www.lolz.team/threads/42/", 42),
    ];
    for (raw, expected) in cases {
        let parsed = parse_thread_ref(raw).expect("valid thread reference");
        assert_eq!(parsed.get(), expected, "input: {raw}");
    }
}

#[test]
fn rejects_invalid_thread_references() {
    assert_eq!(parse_thread_ref(""), Err(ThreadRefError::Empty));
    assert_eq!(parse_thread_ref("0"), Err(ThreadRefError::InvalidId));
    assert_eq!(parse_thread_ref("-5"), Err(ThreadRefError::InvalidId));
    assert_eq!(
        parse_thread_ref("https://example.com/threads/123/"),
        Err(ThreadRefError::UnsupportedHost)
    );
    assert_eq!(
        parse_thread_ref("https://lolz.team/members/123/"),
        Err(ThreadRefError::InvalidPath)
    );
    assert_eq!(
        parse_thread_ref("https://lolz.team/threads/abc/"),
        Err(ThreadRefError::InvalidId)
    );
    assert_eq!(
        parse_thread_ref("https://lolz.team/threads/0/"),
        Err(ThreadRefError::InvalidId)
    );
}

#[test]
fn canonical_url_round_trips() {
    let id = ThreadId::new(77).expect("valid id");
    let url = canonical_thread_url(id);
    assert_eq!(url, "https://lolz.team/threads/77/");
    assert_eq!(parse_thread_ref(&url), Ok(id));
}

proptest! {
    #[test]
    fn any_positive_id_builds_a_parseable_url(id in 1_i64..1_000_000_000) {
        let thread_id = ThreadId::new(id).expect("positive id");
        let url = canonical_thread_url(thread_id);
        prop_assert_eq!(parse_thread_ref(&url), Ok(thread_id));
    }

    #[test]
    fn random_input_never_panics(raw in ".*") {
        let _ = parse_thread_ref(&raw);
    }

    #[test]
    fn callback_round_trips(kind in 0_u8..19, id in 1_i64..1_000_000_000) {
        let callback = match kind {
            0 => Callback::Menu,
            1 => Callback::Positions,
            2 => Callback::Top(id),
            3 => Callback::RecentBumps(id),
            4 => Callback::Subscriptions,
            5 => Callback::ToggleWatch(id),
            6 => Callback::Forums,
            7 => Callback::CycleForumAlert(id),
            8 => Callback::RemoveForum(id),
            9 => Callback::Settings,
            10 => Callback::Status,
            11 => Callback::TogglePause,
            12 => Callback::BumpList,
            13 => Callback::BumpConfirm(id),
            15 => Callback::Conversations,
            16 => Callback::OpenConversation(id),
            17 => Callback::MarkConversationRead(id),
            _ => Callback::BumpNow(id),
        };
        let encoded = callback.encode();
        prop_assert!(encoded.len() <= 64);
        prop_assert_eq!(Callback::parse(&encoded), Ok(callback));
    }
}

#[test]
fn callback_parser_rejects_garbage() {
    assert!(Callback::parse("").is_err());
    assert!(Callback::parse("menu:1").is_err());
    assert!(Callback::parse("top:0").is_err());
    assert!(Callback::parse("top:abc").is_err());
    assert!(Callback::parse("unknown").is_err());
}

#[test]
fn watch_events_parse_combinations() {
    assert_eq!(WatchEvents::parse("all").expect("all"), WatchEvents::ALL);
    assert_eq!(
        WatchEvents::parse("replies").expect("replies"),
        WatchEvents {
            replies: true,
            bumps: false
        }
    );
    assert_eq!(
        WatchEvents::parse("replies,bumps").expect("combo"),
        WatchEvents::ALL
    );
    assert!(WatchEvents::parse("").is_err());
    assert!(WatchEvents::parse("likes").is_err());
    assert_eq!(
        parse_watch_events_or_all(None).expect("default"),
        WatchEvents::ALL
    );
}

#[test]
fn quiet_hours_handle_midnight_wrap() {
    let quiet = QuietHours::parse("23:00-09:00")
        .expect("valid quiet hours")
        .expect("enabled");
    assert!(quiet.contains(23 * 60));
    assert!(quiet.contains(0));
    assert!(quiet.contains(8 * 60 + 59));
    assert!(!quiet.contains(9 * 60));
    assert!(!quiet.contains(12 * 60));
    assert_eq!(quiet.seconds_until_end(23 * 60 + 30), 9 * 3600 + 30 * 60);
    assert_eq!(quiet.format(), "23:00-09:00");

    let day = QuietHours::parse("09:00-18:00")
        .expect("valid quiet hours")
        .expect("enabled");
    assert!(!day.contains(8 * 60));
    assert!(day.contains(9 * 60));
    assert!(!day.contains(18 * 60));

    assert_eq!(QuietHours::parse("off").expect("off"), None);
    assert!(QuietHours::parse("12:00-12:00").is_err());
    assert!(QuietHours::parse("25:00-09:00").is_err());
}

#[test]
fn setting_values_are_validated_and_normalized() {
    assert_eq!(
        normalize_setting(KEY_SUB_POLL_INTERVAL, " 120 ").expect("valid"),
        "120"
    );
    assert!(normalize_setting(KEY_SUB_POLL_INTERVAL, "10").is_err());
    assert_eq!(normalize_setting(KEY_TRACK_PAGES, "5").expect("valid"), "5");
    assert!(normalize_setting(KEY_TRACK_PAGES, "6").is_err());
    assert_eq!(
        normalize_setting(KEY_QUIET_HOURS, "off").expect("valid"),
        "off"
    );
    assert_eq!(
        normalize_setting(KEY_QUIET_HOURS, "23:00-9:00").expect("valid"),
        "23:00-09:00"
    );
    assert_eq!(
        normalize_setting(KEY_PM_POLL_INTERVAL, "30").expect("valid"),
        "30"
    );
    assert!(normalize_setting(KEY_PM_POLL_INTERVAL, "29").is_err());
    assert_eq!(
        normalize_setting(KEY_PM_ALERTS, " ON ").expect("valid"),
        "on"
    );
    assert_eq!(normalize_setting(KEY_PM_ALERTS, "0").expect("valid"), "off");
    assert!(normalize_setting(KEY_PM_ALERTS, "maybe").is_err());
    assert!(normalize_setting("unknown", "1").is_err());
}

#[test]
fn alert_modes_cycle() {
    assert_eq!(AlertMode::parse("off").expect("off"), AlertMode::Off);
    assert_eq!(AlertMode::parse("ABOVE").expect("above"), AlertMode::Above);
    assert_eq!(AlertMode::All.next(), AlertMode::Off);
    assert_eq!(AlertMode::Off.next(), AlertMode::Above);
    assert!(AlertMode::parse("everything").is_err());
}

#[test]
fn bump_due_rules() {
    assert!(is_bump_due(true, None, 100));
    assert!(is_bump_due(true, Some(100), 100));
    assert!(!is_bump_due(true, Some(101), 100));
    assert!(!is_bump_due(false, None, 100));
    assert!(!is_bump_due(false, Some(50), 100));
    assert_eq!(bump_error_backoff(100, 0, Some(5)), 105);
    assert_eq!(bump_error_backoff(100, 0, Some(99_999)), 3700);
    assert!(bump_error_backoff(100, 3, None) > 100);
    assert_eq!(bump_error_backoff(100, 20, None), 1900);
}

proptest! {
    #[test]
    fn bump_never_due_before_availability(now in 0_i64..2_000_000_000, delta in 1_i64..1_000_000) {
        prop_assert!(!is_bump_due(true, Some(now + delta), now));
        prop_assert!(is_bump_due(true, Some(now), now));
    }
}

fn sample_replies() -> EventPayload {
    EventPayload::NewReplies {
        thread_id: 10,
        title: "Test".to_owned(),
        view_url: "https://lolz.team/threads/10/".to_owned(),
        posts: vec![
            ReplyPreview {
                post_id: 5,
                user_id: 1,
                username: "a".to_owned(),
                post_date: 100,
                text: "one".to_owned(),
            },
            ReplyPreview {
                post_id: 9,
                user_id: 2,
                username: "b".to_owned(),
                post_date: 200,
                text: "two".to_owned(),
            },
        ],
    }
}

#[test]
fn event_dedup_keys_are_stable() {
    let own = EventPayload::OwnBump {
        thread_id: 10,
        title: "t".to_owned(),
        view_url: "u".to_owned(),
        forum_id: 1,
        bump_ts: 500,
        pos: None,
        live_pos: None,
        next_available_at: None,
    };
    let detected = EventPayload::DetectedBump {
        thread_id: 10,
        title: "t".to_owned(),
        view_url: "u".to_owned(),
        forum_id: 1,
        user_id: 2,
        username: "x".to_owned(),
        bump_ts: 500,
        interval_sec: None,
        pos_before: None,
        pos_after: 3,
        live_pos_after: 3,
        sticky: false,
        my_pos: None,
        my_live_pos: None,
        own: false,
    };
    let thread_bumped = EventPayload::ThreadBumped {
        thread_id: 10,
        title: "t".to_owned(),
        view_url: "u".to_owned(),
        forum_id: 1,
        user_id: 2,
        username: "x".to_owned(),
        bump_ts: 500,
    };
    assert_eq!(own.dedup_key(), "bump:10:500");
    assert_eq!(own.dedup_key(), detected.dedup_key());
    assert_eq!(own.dedup_key(), thread_bumped.dedup_key());
    assert_eq!(sample_replies().dedup_key(), "replies:10:9");
    assert_eq!(own.kind(), "own_bump");
    assert_eq!(detected.kind(), "detected_bump");
    assert_eq!(thread_bumped.kind(), "thread_bumped");
    assert_eq!(sample_replies().kind(), "new_replies");

    let private = EventPayload::NewPrivateMessages {
        conversation_id: 10,
        title: "t".to_owned(),
        view_url: "u".to_owned(),
        is_group: false,
        messages: vec![
            PrivateMessagePreview {
                message_id: 3,
                user_id: 2,
                username: "x".to_owned(),
                created_at: 100,
                text: "a".to_owned(),
            },
            PrivateMessagePreview {
                message_id: 9,
                user_id: 2,
                username: "x".to_owned(),
                created_at: 200,
                text: "b".to_owned(),
            },
        ],
    };
    assert_eq!(private.dedup_key(), "pm:10:9");
    assert_eq!(private.kind(), "new_private_messages");
    let json = serde_json::to_string(&private).expect("serialize pm");
    assert_eq!(
        serde_json::from_str::<EventPayload>(&json).expect("deserialize pm"),
        private
    );
}

#[test]
fn event_payloads_round_trip_json() {
    let payload = sample_replies();
    let json = serde_json::to_string(&payload).expect("serialize");
    let decoded: EventPayload = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(decoded, payload);
}

#[test]
fn text_helpers_handle_unicode_and_html() {
    assert_eq!(html_escape("a<b>&c"), "a&lt;b&gt;&amp;c");
    assert_eq!(
        html_attr_escape("https://x.test/a\"b&c<d>"),
        "https://x.test/a&quot;b&amp;c&lt;d&gt;"
    );
    assert_eq!(truncate_chars("abcdef", 4), "abc…");
    assert_eq!(truncate_chars("abc", 3), "abc");
    assert_eq!(truncate_chars("привет", 3), "пр…");
    assert_eq!(snippet("[IMG]\n\nПривет   мир\n\n[IMG]", 50), "Привет мир");
    assert_eq!(format_duration_ru(Some(65_100)), "18ч 05м");
    assert_eq!(format_duration_ru(Some(90_000)), "1д 1ч");
    assert_eq!(format_duration_ru(None), "-");
    assert_eq!(guess_cooldown_label(Some(18 * 3600)), "~18ч");
    assert_eq!(guess_cooldown_label(Some(12 * 3600)), "~12ч");
    assert_eq!(guess_cooldown_label(None), "?");
}
