use lolz_bot::domain::bump::{bump_error_backoff, is_bump_due};
use lolz_bot::domain::callback::{Callback, DialogueTarget};
use lolz_bot::domain::event::{EventPayload, ReplyPreview};
use lolz_bot::domain::i18n::Lang;
use lolz_bot::domain::settings::{
    normalize_setting, parse_utc_offset, parse_watch_events_or_all, AlertMode, QuietHours,
    KEY_LANG, KEY_QUIET_HOURS, KEY_SUB_POLL_INTERVAL, KEY_TRACK_PAGES, KEY_UTC_OFFSET,
};
use lolz_bot::domain::subscription::WatchEvents;
use lolz_bot::domain::text::{
    format_duration, html_attr_escape, html_escape, snippet, truncate_chars,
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
    fn callback_round_trips(kind in 0_u8..51, id in 1_i64..1_000_000_000) {
        let callback = match kind {
            0 => Callback::Menu,
            1 => Callback::Top(id),
            2 => Callback::RecentBumps(id),
            3 => Callback::Subscriptions,
            4 => Callback::SetWatch(id, true),
            5 => Callback::SetWatch(id, false),
            6 => Callback::Forums,
            7 => Callback::SetForumAlert(id, AlertMode::Above),
            8 => Callback::SetForumNew(id, true),
            9 => Callback::RemoveForum(id),
            10 => Callback::Settings,
            11 => Callback::Status,
            12 => Callback::SetPaused(true),
            13 => Callback::SetPaused(false),
            14 => Callback::SetLang(Lang::Ru),
            15 => Callback::SetLang(Lang::En),
            16 => Callback::TokenHelp,
            17 => Callback::BumpList,
            18 => Callback::BumpConfirm(id),
            19 => Callback::BumpNow(id),
            20 => Callback::RemoveBumpThread(id),
            21 => Callback::OnboardingDone,
            22 => Callback::ConfirmRemoveForum(id),
            23 => Callback::ConfirmRemoveBumpThread(id),
            24 => Callback::ConfirmRemoveSubscription(id),
            25 => Callback::BumpThreads,
            26 => Callback::BumpThread(id),
            27 => Callback::SetBumpEnabled(id, true),
            28 => Callback::BumpAddStart,
            29 => Callback::CancelDialogue(DialogueTarget::BumpAdd),
            30 => Callback::CancelDialogue(DialogueTarget::ForumAdd),
            31 => Callback::CancelDialogue(DialogueTarget::SubAdd),
            32 => Callback::CancelDialogue(DialogueTarget::Settings),
            33 => Callback::Help,
            34 => Callback::ForumList,
            35 => Callback::ForumDetail(id),
            36 => Callback::ForumAddStart,
            37 => Callback::SubscriptionList,
            38 => Callback::SubscriptionDetail(id),
            39 => Callback::SubscriptionAddStart,
            40 => Callback::SetSubscriptionReplies(id, false),
            41 => Callback::SetSubscriptionBumps(id, false),
            42 => Callback::SetSettingsLang(Lang::Ru),
            43 => Callback::SetSettingsPaused(false),
            44 => Callback::TimezonePicker,
            45 => Callback::SetTimezone((id % 1200) - 600),
            46 => Callback::EditQuietHours,
            47 => Callback::EditSubInterval,
            48 => Callback::EditTrackInterval,
            49 => Callback::EditTrackPages,
            _ => Callback::EditBumpInterval,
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
    assert!(normalize_setting("unknown", "1").is_err());
    assert!(normalize_setting("pm_alerts", "on").is_err());
    assert!(normalize_setting("pm_poll_interval_sec", "60").is_err());
}

#[test]
fn alert_modes_cycle() {
    assert_eq!(AlertMode::parse("off").expect("off"), AlertMode::Off);
    assert_eq!(AlertMode::parse("ABOVE").expect("above"), AlertMode::Above);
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
        pos_before: None,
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
        my_pos: None,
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
}

#[test]
fn event_payloads_round_trip_json() {
    let payload = sample_replies();
    let json = serde_json::to_string(&payload).expect("serialize");
    let decoded: EventPayload = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(decoded, payload);

    let legacy = r#"{"type":"own_bump","thread_id":10,"title":"t","view_url":"u","forum_id":1,"bump_ts":500,"pos":2,"live_pos":1,"next_available_at":null}"#;
    let decoded: EventPayload = serde_json::from_str(legacy).expect("legacy payload");
    assert_eq!(
        decoded,
        EventPayload::OwnBump {
            thread_id: 10,
            title: "t".to_owned(),
            view_url: "u".to_owned(),
            forum_id: 1,
            bump_ts: 500,
            pos: Some(2),
            pos_before: None,
            next_available_at: None,
        }
    );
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
    assert_eq!(format_duration(Some(65_100), Lang::Ru), "18ч 05м");
    assert_eq!(format_duration(Some(90_000), Lang::Ru), "1д 1ч");
    assert_eq!(format_duration(Some(65_100), Lang::En), "18h 05m");
    assert_eq!(format_duration(None, Lang::Ru), "-");
    assert_eq!(normalize_setting(KEY_LANG, "EN").expect("en"), "en");
    assert!(normalize_setting(KEY_LANG, "de").is_err());
    assert_eq!(parse_utc_offset("+03:00").expect("offset"), 180);
    assert_eq!(parse_utc_offset("UTC-05:30").expect("offset"), -330);
    assert_eq!(parse_utc_offset("0").expect("offset"), 0);
    assert!(parse_utc_offset("+15:00").is_err());
    assert_eq!(
        normalize_setting(KEY_UTC_OFFSET, "UTC+04:00").expect("offset setting"),
        "240"
    );
}

#[test]
fn validation_errors_and_labels_are_localized() {
    let error = normalize_setting(KEY_SUB_POLL_INTERVAL, "10").expect_err("range error");
    assert_eq!(
        error.message(Lang::Ru),
        "интервал должен быть 60..3600 секунд"
    );
    assert_eq!(error.message(Lang::En), "interval must be 60..3600 seconds");
    assert!(error.to_string().contains("60..3600 seconds"));

    let quiet = QuietHours::parse("12:00-12:00").expect_err("equal window");
    assert_eq!(
        quiet.message(Lang::En),
        "quiet hours start and end must differ"
    );
    let lang_error = Lang::parse("de").expect_err("bad language");
    assert_eq!(lang_error.message(Lang::En), "language must be ru or en");
    assert_eq!(WatchEvents::ALL.label(Lang::En), "replies and bumps");
    assert_eq!(
        AlertMode::parse("nope")
            .expect_err("bad alert mode")
            .message(Lang::En),
        "alert mode must be off, above, or all"
    );
}
