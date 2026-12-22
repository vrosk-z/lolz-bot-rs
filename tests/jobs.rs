use std::sync::Arc;

use lolz_bot::context::AppContext;
use lolz_bot::domain::event::EventPayload;
use lolz_bot::domain::settings::{KEY_PM_ALERTS, KEY_QUIET_HOURS, KEY_TRACK_PAGES};
use lolz_bot::domain::subscription::WatchEvents;
use lolz_bot::jobs::bumper::{bump_once, manual_bump, ManualBumpOutcome};
use lolz_bot::jobs::notifier::notify_once;
use lolz_bot::jobs::pm::poll_pm_once;
use lolz_bot::jobs::poller::poll_once;
use lolz_bot::jobs::tracker::track_once;
use lolz_bot::lolz::LolzClient;
use lolz_bot::presentation::time::msk_minute_of_day;
use lolz_bot::storage::{now_epoch, Database};
use lolz_bot::telegram::TelegramClient;
use mockito::Server;
use secrecy::SecretString;
use tempfile::TempDir;

async fn open_db() -> (TempDir, Database) {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = Database::connect(&dir.path().join("test.db"))
        .await
        .expect("connect");
    (dir, db)
}

fn context(db: &Database, lolz_url: &str, tg_url: &str) -> AppContext {
    AppContext {
        db: db.clone(),
        lolz: Arc::new(
            LolzClient::new(SecretString::from("lolz-token".to_owned()), lolz_url)
                .expect("lolz client"),
        ),
        tg: Arc::new(
            TelegramClient::new(SecretString::from("TESTTOKEN".to_owned()), tg_url)
                .expect("telegram client"),
        ),
        admin_id: 1,
    }
}

fn thread_json(
    thread_id: i64,
    bump_ts: i64,
    bump_can: bool,
    next_available: Option<i64>,
) -> String {
    let next = next_available.map_or_else(|| "null".to_owned(), |value| value.to_string());
    let error = if bump_can { "null" } else { "\"wait\"" };
    format!(
        r#"{{"thread_id":{thread_id},"node_id":1039,"title":"Thread {thread_id}","user_id":7,"username":"bob","view_url":"https://lolz.team/threads/{thread_id}/","sticky":false,"discussion_open":true,"discussion_state":"visible","last_bump_date":{bump_ts},"last_post_id":60,"last_post_date":{bump_ts},"reply_count":2,"view_count":10,"bump":{{"can":{bump_can},"available_count":0,"error":{error},"next_available_time":{next}}}}}"#,
        bump_can = if bump_can { "true" } else { "false" }
    )
}

#[tokio::test]
async fn tracker_baselines_then_detects_bumps_and_dedups() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.set_setting_validated(KEY_TRACK_PAGES, "1", now)
        .await
        .expect("pages");
    db.add_forum(1039, "Free", now).await.expect("forum");

    let mut first = Server::new_async().await;
    let mock1 = first
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::AllOf(vec![
            mockito::Matcher::UrlEncoded("forum_id".into(), "1039".into()),
            mockito::Matcher::UrlEncoded("page".into(), "1".into()),
            mockito::Matcher::UrlEncoded("limit".into(), "20".into()),
        ]))
        .with_status(200)
        .with_body(format!(
            r#"{{"threads":[{},{}]}}"#,
            thread_json(100, 1000, false, None),
            thread_json(101, 1000, false, None)
        ))
        .create_async()
        .await;
    let ctx1 = context(&db, &first.url(), "http://127.0.0.1:9");
    track_once(&ctx1).await.expect("baseline");
    mock1.assert_async().await;
    assert!(db.recent_bumps(1039, 10).await.expect("recent").is_empty());
    assert_eq!(db.pending_outbox_count().await.expect("outbox"), 0);
    assert_eq!(
        db.get_thread(100).await.expect("thread").expect("row").pos,
        Some(1)
    );

    db.upsert_subscription(100, WatchEvents::ALL, 0, 1000, now)
        .await
        .expect("subscribe");

    let mut second = Server::new_async().await;
    let _mock2 = second
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(
            r#"{{"threads":[{},{}]}}"#,
            thread_json(100, 2000, false, None),
            thread_json(101, 1000, false, None)
        ))
        .create_async()
        .await;
    let ctx2 = context(&db, &second.url(), "http://127.0.0.1:9");
    track_once(&ctx2).await.expect("bump");
    let track_error = db
        .get_state(lolz_bot::storage::state::STATE_LAST_TRACK_ERROR)
        .await
        .expect("state");
    assert!(track_error.is_none(), "tracker error: {track_error:?}");
    let recent = db.recent_bumps(1039, 10).await.expect("recent");
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].thread_id, 100);
    assert_eq!(recent[0].interval_sec, Some(1000));
    assert_eq!(db.pending_outbox_count().await.expect("outbox"), 1);
    let due = db.due_outbox(now + 1, 10).await.expect("due");
    assert_eq!(due[0].dedup_key, "bump:100:2000");

    let ctx3 = context(&db, &second.url(), "http://127.0.0.1:9");
    track_once(&ctx3).await.expect("same listing");
    assert_eq!(db.pending_outbox_count().await.expect("outbox"), 1);
    assert_eq!(db.recent_bumps(1039, 10).await.expect("recent").len(), 1);

    db.set_forum_alert_mode(1039, lolz_bot::domain::settings::AlertMode::All)
        .await
        .expect("alert");
    let mut third = Server::new_async().await;
    let _mock3 = third
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(
            r#"{{"threads":[{},{}]}}"#,
            thread_json(100, 2000, false, None),
            thread_json(101, 1500, false, None)
        ))
        .create_async()
        .await;
    let ctx4 = context(&db, &third.url(), "http://127.0.0.1:9");
    track_once(&ctx4).await.expect("forum alert");
    assert_eq!(db.pending_outbox_count().await.expect("outbox"), 2);
}

#[tokio::test]
async fn poller_emits_bump_and_reply_events_once() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.upsert_subscription(200, WatchEvents::ALL, 55, 1000, now)
        .await
        .expect("subscribe");

    let mut server = Server::new_async().await;
    let _thread_mock = server
        .mock("GET", "/threads/200")
        .with_status(200)
        .with_body(format!(
            r#"{{"thread":{}}}"#,
            thread_json(200, 2000, false, None)
        ))
        .create_async()
        .await;
    let _posts_mock = server
        .mock("GET", "/posts")
        .match_query(mockito::Matcher::AllOf(vec![
            mockito::Matcher::UrlEncoded("thread_id".into(), "200".into()),
            mockito::Matcher::UrlEncoded("limit".into(), "20".into()),
        ]))
        .with_status(200)
        .with_body(
            r#"{"posts":[
                {"post_id":60,"thread_id":200,"user_id":8,"username":"carol","post_date":1999,"message_plain_text":"new one","is_first_post":false},
                {"post_id":56,"thread_id":200,"user_id":9,"username":"dave","post_date":1998,"message_plain_text":"[IMG] second","is_first_post":false},
                {"post_id":55,"thread_id":200,"user_id":9,"username":"dave","post_date":1500,"message_plain_text":"old","is_first_post":false},
                {"post_id":1,"thread_id":200,"user_id":7,"username":"bob","post_date":1000,"message_plain_text":"first","is_first_post":true}
            ]}"#,
        )
        .create_async()
        .await;

    let ctx = context(&db, &server.url(), "http://127.0.0.1:9");
    poll_once(&ctx).await.expect("poll");

    let due = db.due_outbox(now + 1, 10).await.expect("due");
    assert_eq!(due.len(), 2);
    let keys: Vec<&str> = due.iter().map(|event| event.dedup_key.as_str()).collect();
    assert!(keys.contains(&"bump:200:2000"));
    assert!(keys.contains(&"replies:200:60"));

    let replies = due
        .iter()
        .find(|event| event.kind == "new_replies")
        .expect("replies event");
    let payload: EventPayload = serde_json::from_str(&replies.payload).expect("payload");
    match payload {
        EventPayload::NewReplies { posts, .. } => {
            assert_eq!(posts.len(), 2);
            assert_eq!(posts[0].post_id, 56);
            assert_eq!(posts[0].text, "second");
            assert_eq!(posts[1].post_id, 60);
        }
        other => panic!("unexpected payload: {other:?}"),
    }

    let subscription = db.get_subscription(200).await.expect("get").expect("sub");
    assert_eq!(subscription.cursor_post_id, 60);
    assert_eq!(subscription.cursor_bump_ts, 2000);

    let mut second = Server::new_async().await;
    let second_mock = second
        .mock("GET", "/threads/200")
        .expect(0)
        .create_async()
        .await;
    let ctx2 = context(&db, &second.url(), "http://127.0.0.1:9");
    poll_once(&ctx2).await.expect("second poll");
    second_mock.assert_async().await;
    assert_eq!(db.pending_outbox_count().await.expect("outbox"), 2);
}

#[tokio::test]
async fn bumper_respects_cooldown_and_bumps_when_due() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();

    db.add_bump_thread(300, now).await.expect("add");
    let mut cooldown = Server::new_async().await;
    let cooldown_get = cooldown
        .mock("GET", "/threads/300")
        .with_status(200)
        .with_body(format!(
            r#"{{"thread":{}}}"#,
            thread_json(300, 1000, false, Some(now + 3600))
        ))
        .create_async()
        .await;
    let cooldown_post = cooldown
        .mock("POST", "/threads/300/bump")
        .expect(0)
        .create_async()
        .await;
    let ctx = context(&db, &cooldown.url(), "http://127.0.0.1:9");
    bump_once(&ctx).await;
    cooldown_get.assert_async().await;
    cooldown_post.assert_async().await;
    let row = db.get_bump_thread(300).await.expect("get").expect("row");
    assert_eq!(row.next_available_at, Some(now + 3600));
    assert!(row.last_error.is_none());
    assert_eq!(db.pending_outbox_count().await.expect("outbox"), 0);

    db.add_bump_thread(301, now).await.expect("add 301");
    let mut due = Server::new_async().await;
    let due_get = due
        .mock("GET", "/threads/301")
        .with_status(200)
        .with_body(format!(
            r#"{{"thread":{}}}"#,
            thread_json(301, 1000, true, None)
        ))
        .expect_at_least(1)
        .create_async()
        .await;
    let due_post = due
        .mock("POST", "/threads/301/bump")
        .with_status(200)
        .with_body(r#"{"status":"ok","message":"bumped"}"#)
        .expect(1)
        .create_async()
        .await;
    let ctx = context(&db, &due.url(), "http://127.0.0.1:9");
    bump_once(&ctx).await;
    due_get.assert_async().await;
    due_post.assert_async().await;
    assert_eq!(db.pending_outbox_count().await.expect("outbox"), 1);
    let row = db.get_bump_thread(301).await.expect("get").expect("row");
    assert!(row.last_bump_at.is_some());
}

#[tokio::test]
async fn manual_bump_reports_outcome_without_outbox_duplicate() {
    let (_dir, db) = open_db().await;
    let mut server = Server::new_async().await;
    let _get = server
        .mock("GET", "/threads/302")
        .with_status(200)
        .with_body(format!(
            r#"{{"thread":{}}}"#,
            thread_json(302, 1000, true, None)
        ))
        .create_async()
        .await;
    let _post = server
        .mock("POST", "/threads/302/bump")
        .with_status(200)
        .with_body(r#"{"status":"ok","message":"bumped"}"#)
        .create_async()
        .await;
    let ctx = context(&db, &server.url(), "http://127.0.0.1:9");
    let outcome = manual_bump(&ctx, 302).await.expect("manual bump");
    match outcome {
        ManualBumpOutcome::Bumped { payload } => {
            assert_eq!(payload.kind(), "own_bump");
        }
        other => panic!("unexpected outcome: {other:?}"),
    }
    assert_eq!(db.pending_outbox_count().await.expect("outbox"), 1);

    let mut cooling = Server::new_async().await;
    let _get = cooling
        .mock("GET", "/threads/303")
        .with_status(200)
        .with_body(format!(
            r#"{{"thread":{}}}"#,
            thread_json(303, 1000, false, Some(now_epoch() + 3600))
        ))
        .create_async()
        .await;
    let ctx = context(&db, &cooling.url(), "http://127.0.0.1:9");
    let outcome = manual_bump(&ctx, 303).await.expect("manual cooldown");
    assert!(matches!(outcome, ManualBumpOutcome::NotDue { .. }));
}

fn msk_hhmm(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

#[tokio::test]
async fn notifier_delivers_defers_when_paused_and_quiet() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    let payload = EventPayload::ThreadBumped {
        thread_id: 1,
        title: "T".to_owned(),
        view_url: "https://lolz.team/threads/1/".to_owned(),
        forum_id: 1039,
        user_id: 2,
        username: "u".to_owned(),
        bump_ts: now,
    };

    let mut server = Server::new_async().await;
    let send_mock = server
        .mock("POST", "/botTESTTOKEN/sendMessage")
        .match_header(
            "content-type",
            mockito::Matcher::Regex("application/json".into()),
        )
        .with_status(200)
        .with_body(
            r#"{"ok":true,"result":{"message_id":1,"date":0,"chat":{"id":1,"type":"private"}}}"#,
        )
        .expect(1)
        .create_async()
        .await;

    db.enqueue_event(&payload, now).await.expect("enqueue");
    db.set_paused(true, now).await.expect("pause");
    let ctx = context(&db, "http://127.0.0.1:9", &server.url());
    notify_once(&ctx).await.expect("paused");
    assert_eq!(db.pending_outbox_count().await.expect("pending"), 1);

    db.set_paused(false, now).await.expect("resume");
    let minute = msk_minute_of_day(now_epoch());
    let start = (minute + 1439) % 1440;
    let end = (minute + 2) % 1440;
    let quiet = format!("{}-{}", msk_hhmm(start), msk_hhmm(end));
    db.set_setting_validated(KEY_QUIET_HOURS, &quiet, now)
        .await
        .expect("quiet");
    notify_once(&ctx).await.expect("quiet");
    assert_eq!(db.pending_outbox_count().await.expect("pending"), 1);
    assert!(db
        .due_outbox(now_epoch() + 1, 10)
        .await
        .expect("deferred")
        .is_empty());

    db.set_setting_validated(KEY_QUIET_HOURS, "off", now)
        .await
        .expect("quiet off");
    let deferred = db
        .due_outbox(now_epoch() + 100_000, 10)
        .await
        .expect("due later");
    assert_eq!(deferred.len(), 1);
    db.defer_outbox(deferred[0].id, 0).await.expect("undefer");
    notify_once(&ctx).await.expect("deliver");
    assert_eq!(db.pending_outbox_count().await.expect("pending"), 0);
    send_mock.assert_async().await;
}

#[tokio::test]
async fn bumper_respects_long_poll_interval_and_escalates_error_backoff() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.set_setting_validated(
        lolz_bot::domain::settings::KEY_BUMP_POLL_INTERVAL,
        "600",
        now,
    )
    .await
    .expect("bump interval");
    db.add_bump_thread(400, now).await.expect("add");

    let mut failing = Server::new_async().await;
    let _fail_mock = failing
        .mock("GET", "/threads/400")
        .with_status(500)
        .with_body(r#"{"errors":["boom"]}"#)
        .create_async()
        .await;
    let ctx = context(&db, &failing.url(), "http://127.0.0.1:9");
    let wait = bump_once(&ctx).await;
    assert_eq!(wait, 600);
    let first = db.get_bump_thread(400).await.expect("get").expect("row");
    assert_eq!(first.error_attempts, 1);
    let first_delay = first.next_available_at.expect("next") - now;
    assert!((25..=35).contains(&first_delay));

    db.update_bump_check(400, Some(now - 1), now, Some("err"))
        .await
        .expect("force due");
    bump_once(&ctx).await;
    let second = db.get_bump_thread(400).await.expect("get").expect("row");
    assert_eq!(second.error_attempts, 3);
    let second_delay = second.next_available_at.expect("next") - now;
    assert!(
        second_delay >= 115,
        "expected escalated backoff, got {second_delay}"
    );

    let mut cooling = Server::new_async().await;
    let _cool_mock = cooling
        .mock("GET", "/threads/400")
        .with_status(200)
        .with_body(format!(
            r#"{{"thread":{}}}"#,
            thread_json(400, 1000, false, Some(now + 3600))
        ))
        .create_async()
        .await;
    db.update_bump_check(400, Some(now - 1), now, Some("err"))
        .await
        .expect("force due again");
    let ctx_cool = context(&db, &cooling.url(), "http://127.0.0.1:9");
    bump_once(&ctx_cool).await;
    let reset = db.get_bump_thread(400).await.expect("get").expect("row");
    assert_eq!(reset.error_attempts, 0);
    assert!(reset.last_error.is_none());
}

#[tokio::test]
async fn poller_delivers_first_reply_when_cursor_is_zero() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.upsert_subscription(205, WatchEvents::ALL, 0, 1000, now)
        .await
        .expect("subscribe");

    let mut server = Server::new_async().await;
    let _thread_mock = server
        .mock("GET", "/threads/205")
        .with_status(200)
        .with_body(format!(
            r#"{{"thread":{}}}"#,
            thread_json(205, 1000, false, None)
        ))
        .create_async()
        .await;
    let _posts_mock = server
        .mock("GET", "/posts")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(
            r#"{"posts":[
                {"post_id":60,"thread_id":205,"user_id":8,"username":"carol","post_date":1999,"message_plain_text":"first reply","is_first_post":false},
                {"post_id":1,"thread_id":205,"user_id":7,"username":"bob","post_date":1000,"message_plain_text":"op","is_first_post":true}
            ]}"#,
        )
        .create_async()
        .await;
    let ctx = context(&db, &server.url(), "http://127.0.0.1:9");
    poll_once(&ctx).await.expect("poll");

    let due = db.due_outbox(now + 1, 10).await.expect("due");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].dedup_key, "replies:205:60");
    let sub = db.get_subscription(205).await.expect("get").expect("sub");
    assert_eq!(sub.cursor_post_id, 60);
}

#[tokio::test]
async fn notifier_rate_limit_does_not_consume_retry_attempts() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    let payload = EventPayload::ThreadBumped {
        thread_id: 2,
        title: "T".to_owned(),
        view_url: "https://lolz.team/threads/2/".to_owned(),
        forum_id: 1039,
        user_id: 2,
        username: "u".to_owned(),
        bump_ts: now,
    };
    db.enqueue_event(&payload, now).await.expect("enqueue");

    let mut server = Server::new_async().await;
    let _mock = server
        .mock("POST", "/botTESTTOKEN/sendMessage")
        .with_status(429)
        .with_body(
            r#"{"ok":false,"error_code":429,"description":"Too Many Requests","parameters":{"retry_after":3}}"#,
        )
        .create_async()
        .await;
    let ctx = context(&db, "http://127.0.0.1:9", &server.url());
    notify_once(&ctx).await.expect("rate limited");

    let deferred = db.due_outbox(now + 60, 10).await.expect("deferred");
    assert_eq!(deferred.len(), 1);
    assert_eq!(deferred[0].attempts, 0);
    assert!(deferred[0].failed_at.is_none());
}

#[tokio::test]
async fn tracker_emits_new_thread_after_baseline_once() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.set_setting_validated(KEY_TRACK_PAGES, "1", now)
        .await
        .expect("pages");
    db.add_forum(910, "Поиск исполнителей", now)
        .await
        .expect("forum");
    db.set_forum_alert_new(910, true).await.expect("enable new");

    let mut first = Server::new_async().await;
    let _baseline = first
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(
            r#"{{"threads":[{{"thread_id":500,"node_id":910,"title":"Old","user_id":1,"username":"a","view_url":"https://lolz.team/threads/500/","sticky":false,"discussion_open":true,"discussion_state":"visible","post_date":{now},"last_bump_date":{now},"last_post_id":1,"last_post_date":{now},"reply_count":0,"view_count":5}}]}}"#
        ))
        .create_async()
        .await;
    let ctx1 = context(&db, &first.url(), "http://127.0.0.1:9");
    track_once(&ctx1).await.expect("baseline");
    assert_eq!(
        db.pending_outbox_count().await.expect("no baseline spam"),
        0
    );

    let old_ts = now - 48 * 3600;
    let mut second = Server::new_async().await;
    let _fresh = second
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(
            r#"{{"threads":[
                {{"thread_id":501,"node_id":910,"title":"Нужен бот","user_id":2,"username":"buyer","view_url":"https://lolz.team/threads/501/","sticky":false,"discussion_open":true,"discussion_state":"visible","post_date":{now},"last_bump_date":{now},"last_post_id":2,"last_post_date":{now},"reply_count":0,"view_count":1,"first_post":{{"message_plain_text":"ТЗ: бот на Rust\n[IMG] @buyer_tg"}}}},
                {{"thread_id":502,"node_id":910,"title":"Старая всплывшая","user_id":3,"username":"old","view_url":"https://lolz.team/threads/502/","sticky":false,"discussion_open":true,"discussion_state":"visible","post_date":{old_ts},"last_bump_date":{now},"last_post_id":3,"last_post_date":{now},"reply_count":5,"view_count":50}},
                {{"thread_id":500,"node_id":910,"title":"Old","user_id":1,"username":"a","view_url":"https://lolz.team/threads/500/","sticky":false,"discussion_open":true,"discussion_state":"visible","post_date":{now},"last_bump_date":{now},"last_post_id":1,"last_post_date":{now},"reply_count":0,"view_count":5}}
            ]}}"#
        ))
        .create_async()
        .await;
    let ctx2 = context(&db, &second.url(), "http://127.0.0.1:9");
    track_once(&ctx2).await.expect("new thread");
    let due = db.due_outbox(now + 1, 10).await.expect("due");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].dedup_key, "new_thread:501");
    let payload: EventPayload = serde_json::from_str(&due[0].payload).expect("payload");
    match payload {
        EventPayload::NewThread {
            text, forum_title, ..
        } => {
            assert_eq!(forum_title, "Поиск исполнителей");
            assert_eq!(text, "ТЗ: бот на Rust\n@buyer_tg");
        }
        other => panic!("unexpected payload: {other:?}"),
    }

    let ctx3 = context(&db, &second.url(), "http://127.0.0.1:9");
    track_once(&ctx3).await.expect("repeat");
    assert_eq!(db.pending_outbox_count().await.expect("dedup"), 1);
}

#[tokio::test]
async fn poller_rate_limit_defers_due_subscriptions_and_stops() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.upsert_subscription(700, WatchEvents::ALL, 10, 1000, now)
        .await
        .expect("sub 700");
    db.upsert_subscription(701, WatchEvents::ALL, 10, 1000, now)
        .await
        .expect("sub 701");

    let mut server = Server::new_async().await;
    let limited = server
        .mock("GET", "/threads/700")
        .with_status(429)
        .with_header("retry-after", "7")
        .with_body(r#"{"errors":["slow down"]}"#)
        .expect(1)
        .create_async()
        .await;
    let skipped = server
        .mock("GET", "/threads/701")
        .with_status(200)
        .with_body(r#"{"thread":{}}"#)
        .expect(0)
        .create_async()
        .await;
    let ctx = context(&db, &server.url(), "http://127.0.0.1:9");
    poll_once(&ctx).await.expect("poll");

    limited.assert_async().await;
    skipped.assert_async().await;
    for thread_id in [700, 701] {
        let sub = db
            .get_subscription(thread_id)
            .await
            .expect("get")
            .expect("sub");
        assert!(sub.last_polled_at.expect("polled") >= now + 7);
    }
    let error = db
        .get_state(lolz_bot::storage::state::STATE_LAST_POLL_ERROR)
        .await
        .expect("state")
        .expect("error state");
    assert!(error.contains("rate limited"), "unexpected error: {error}");
    assert_eq!(db.pending_outbox_count().await.expect("outbox"), 0);
}

#[tokio::test]
async fn bumper_rate_limit_backs_off_and_stops_cycle() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.add_bump_thread(710, now).await.expect("add 710");
    db.add_bump_thread(711, now).await.expect("add 711");

    let mut server = Server::new_async().await;
    let limited = server
        .mock("GET", "/threads/710")
        .with_status(429)
        .with_header("retry-after", "5")
        .with_body(r#"{"errors":["slow down"]}"#)
        .expect(1)
        .create_async()
        .await;
    let skipped = server
        .mock("GET", "/threads/711")
        .with_status(200)
        .with_body(r#"{"thread":{}}"#)
        .expect(0)
        .create_async()
        .await;
    let ctx = context(&db, &server.url(), "http://127.0.0.1:9");
    bump_once(&ctx).await;

    limited.assert_async().await;
    skipped.assert_async().await;
    let row = db.get_bump_thread(710).await.expect("get").expect("row");
    assert!(row.next_available_at.expect("backoff") >= now + 5);
    assert!(row.last_error.is_some());
}

#[tokio::test]
async fn tracker_rate_limit_stops_forum_cycle() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.set_setting_validated(KEY_TRACK_PAGES, "1", now)
        .await
        .expect("pages");
    db.add_forum(1039, "First", now).await.expect("forum 1");
    db.add_forum(1040, "Second", now).await.expect("forum 2");

    let mut server = Server::new_async().await;
    let limited = server
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::AllOf(vec![
            mockito::Matcher::UrlEncoded("forum_id".into(), "1039".into()),
            mockito::Matcher::UrlEncoded("page".into(), "1".into()),
            mockito::Matcher::UrlEncoded("limit".into(), "20".into()),
        ]))
        .with_status(429)
        .with_header("retry-after", "9")
        .with_body(r#"{"errors":["slow down"]}"#)
        .expect(1)
        .create_async()
        .await;
    let skipped = server
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::UrlEncoded(
            "forum_id".into(),
            "1040".into(),
        ))
        .expect(0)
        .create_async()
        .await;
    let ctx = context(&db, &server.url(), "http://127.0.0.1:9");
    track_once(&ctx).await.expect("track");

    limited.assert_async().await;
    skipped.assert_async().await;
    let error = db
        .get_state(lolz_bot::storage::state::STATE_LAST_TRACK_ERROR)
        .await
        .expect("state")
        .expect("error state");
    assert!(error.contains("rate limited"), "unexpected error: {error}");
}

fn conversation_json(conversation_id: i64, update_at: i64, unread: i64) -> String {
    format!(
        r#"{{"conversation_id":{conversation_id},"conversation_title":"Deal","creator_user_id":9,"creator_username":"buyer","conversation_create_date":100,"conversation_update_date":{update_at},"conversation_last_read_date":0,"conversation_online_count":1,"is_starred":0,"is_group":0,"is_unread":{unread},"conversation_message_count":3,"conversation_is_new":false,"conversation_is_open":true,"conversation_is_deleted":false,"recipient":{{"user_id":9,"username":"buyer"}},"recipients":[],"links":{{"permalink":"https://lolz.team/conversations/{conversation_id}/","detail":"","messages":"","avatar":""}}}}"#
    )
}

fn pm_message_json(
    message_id: i64,
    unread: i64,
    system: bool,
    username: &str,
    text: &str,
) -> String {
    format!(
        r#"{{"message_id":{message_id},"conversation_id":123,"creator_user_id":9,"creator_username":"{username}","message_create_date":{message_id}00,"message_is_unread":{unread},"message_is_system":{system},"message_edit_date":0,"message_body":"","message_body_plain_text":"{text}"}}"#
    )
}

#[tokio::test]
async fn pm_poller_baselines_then_notifies_only_new_unread_messages() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();

    let mut first = Server::new_async().await;
    let _list = first
        .mock("GET", "/conversations")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(
            r#"{{"conversations":[{}]}}"#,
            conversation_json(123, 1000, 1)
        ))
        .create_async()
        .await;
    let _messages = first
        .mock("GET", "/conversations/123/messages")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(
            r#"{{"messages":[{},{}]}}"#,
            pm_message_json(50, 1, false, "buyer", "old unread"),
            pm_message_json(51, 0, false, "me", "answer")
        ))
        .create_async()
        .await;
    let ctx = context(&db, &first.url(), "http://127.0.0.1:9");
    let report = poll_pm_once(&ctx).await.expect("baseline");
    assert_eq!(report.retry_after_sec, None);
    assert_eq!(db.pending_outbox_count().await.expect("outbox"), 0);
    let row = db
        .get_pm_conversation(123)
        .await
        .expect("get")
        .expect("row");
    assert_eq!(row.last_message_id, 51);
    assert_eq!(row.last_update_date, 1000);
    assert_eq!(
        db.get_state(lolz_bot::storage::state::STATE_PM_BASELINED)
            .await
            .expect("state")
            .as_deref(),
        Some("1")
    );
    assert_eq!(
        db.get_state_i64(lolz_bot::storage::state::STATE_LAST_PM_AT)
            .await
            .expect("pm at"),
        Some(now)
    );

    let mut second = Server::new_async().await;
    let _list2 = second
        .mock("GET", "/conversations")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(
            r#"{{"conversations":[{}]}}"#,
            conversation_json(123, 2000, 1)
        ))
        .create_async()
        .await;
    let _messages2 = second
        .mock("GET", "/conversations/123/messages")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(
            r#"{{"messages":[{},{},{},{}]}}"#,
            pm_message_json(54, 1, true, "system", "user joined"),
            pm_message_json(53, 1, false, "buyer", "Новое\\n[IMG]"),
            pm_message_json(52, 0, false, "me", "own"),
            pm_message_json(51, 0, false, "me", "answer")
        ))
        .create_async()
        .await;
    let ctx2 = context(&db, &second.url(), "http://127.0.0.1:9");
    poll_pm_once(&ctx2).await.expect("new message");
    let due = db.due_outbox(now + 1, 10).await.expect("due");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].dedup_key, "pm:123:53");
    let payload: EventPayload = serde_json::from_str(&due[0].payload).expect("payload");
    match payload {
        EventPayload::NewPrivateMessages {
            conversation_id,
            title,
            view_url,
            is_group,
            messages,
        } => {
            assert_eq!(conversation_id, 123);
            assert_eq!(title, "Deal");
            assert_eq!(view_url, "https://lolz.team/conversations/123/");
            assert!(!is_group);
            assert_eq!(messages.len(), 1);
            assert_eq!(messages[0].message_id, 53);
            assert_eq!(messages[0].username, "buyer");
            assert_eq!(messages[0].text, "Новое");
        }
        other => panic!("unexpected payload: {other:?}"),
    }
    let row = db
        .get_pm_conversation(123)
        .await
        .expect("get")
        .expect("row");
    assert_eq!(row.last_message_id, 54);
    assert_eq!(row.last_update_date, 2000);

    let mut third = Server::new_async().await;
    let _list3 = third
        .mock("GET", "/conversations")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(
            r#"{{"conversations":[{}]}}"#,
            conversation_json(123, 2000, 1)
        ))
        .create_async()
        .await;
    let no_messages = third
        .mock("GET", "/conversations/123/messages")
        .expect(0)
        .create_async()
        .await;
    let ctx3 = context(&db, &third.url(), "http://127.0.0.1:9");
    poll_pm_once(&ctx3).await.expect("unchanged");
    no_messages.assert_async().await;
    assert_eq!(db.pending_outbox_count().await.expect("outbox"), 1);
}

#[tokio::test]
async fn pm_poller_notifies_new_conversation_after_baseline() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    let mut first = Server::new_async().await;
    let _empty = first
        .mock("GET", "/conversations")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(r#"{"conversations":[]}"#)
        .create_async()
        .await;
    let ctx = context(&db, &first.url(), "http://127.0.0.1:9");
    poll_pm_once(&ctx).await.expect("empty baseline");

    let mut second = Server::new_async().await;
    let _list = second
        .mock("GET", "/conversations")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(
            r#"{{"conversations":[{}]}}"#,
            conversation_json(123, 3000, 1)
        ))
        .create_async()
        .await;
    let _messages = second
        .mock("GET", "/conversations/123/messages")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(
            r#"{{"messages":[{},{}]}}"#,
            pm_message_json(61, 0, false, "me", "first"),
            pm_message_json(60, 1, false, "buyer", "hello")
        ))
        .create_async()
        .await;
    let ctx2 = context(&db, &second.url(), "http://127.0.0.1:9");
    poll_pm_once(&ctx2).await.expect("new conversation");
    let due = db.due_outbox(now + 1, 10).await.expect("due");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].dedup_key, "pm:123:60");
}

#[tokio::test]
async fn pm_poller_handles_disabled_mode_and_rate_limit() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.set_setting_validated(KEY_PM_ALERTS, "off", now)
        .await
        .expect("disable pm");
    let mut disabled = Server::new_async().await;
    let no_calls = disabled
        .mock("GET", "/conversations")
        .expect(0)
        .create_async()
        .await;
    let ctx = context(&db, &disabled.url(), "http://127.0.0.1:9");
    poll_pm_once(&ctx).await.expect("disabled");
    no_calls.assert_async().await;

    db.set_setting_validated(KEY_PM_ALERTS, "on", now)
        .await
        .expect("enable pm");
    let mut limited = Server::new_async().await;
    let _rate = limited
        .mock("GET", "/conversations")
        .match_query(mockito::Matcher::Any)
        .with_status(429)
        .with_header("retry-after", "12")
        .with_body(r#"{"errors":["slow down"]}"#)
        .create_async()
        .await;
    let ctx2 = context(&db, &limited.url(), "http://127.0.0.1:9");
    let report = poll_pm_once(&ctx2).await.expect("rate limited");
    assert_eq!(report.retry_after_sec, Some(12));
    let error = db
        .get_state(lolz_bot::storage::state::STATE_LAST_PM_ERROR)
        .await
        .expect("state")
        .expect("error");
    assert!(error.contains("rate limited"), "unexpected error: {error}");
    assert!(db
        .get_state(lolz_bot::storage::state::STATE_PM_BASELINED)
        .await
        .expect("baseline")
        .is_none());
}
