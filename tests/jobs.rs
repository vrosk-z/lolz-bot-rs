use std::sync::Arc;

use lolz_bot::context::{AppContext, ThreadLocks};
use lolz_bot::domain::event::EventPayload;
use lolz_bot::domain::settings::{KEY_QUIET_HOURS, KEY_TRACK_PAGES};
use lolz_bot::domain::subscription::WatchEvents;
use lolz_bot::jobs::bumper::{bump_once, manual_bump, ManualBumpOutcome};
use lolz_bot::jobs::notifier::notify_once;
use lolz_bot::jobs::poller::poll_once;
use lolz_bot::jobs::tracker::track_once;
use lolz_bot::lolz::LolzClient;
use lolz_bot::presentation::time::minute_of_day;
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
        bump_locks: Arc::new(ThreadLocks::default()),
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
    let old_thread = lolz_bot::domain::thread::ThreadInfo::from(
        &serde_json::from_str::<lolz_bot::lolz::models::ThreadDto>(&thread_json(
            301, 1000, true, None,
        ))
        .expect("thread dto"),
    );
    let mut tx = db.begin_immediate().await.expect("tx");
    lolz_bot::storage::Database::upsert_thread_position_tx(&mut tx, &old_thread, 78, 60, now)
        .await
        .expect("seed position");
    tx.commit().await.expect("commit");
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
    let due_listing = due
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::AllOf(vec![
            mockito::Matcher::UrlEncoded("forum_id".into(), "1039".into()),
            mockito::Matcher::UrlEncoded("page".into(), "1".into()),
            mockito::Matcher::UrlEncoded("limit".into(), "20".into()),
        ]))
        .with_status(200)
        .with_body(format!(
            r#"{{"threads":[{},{}]}}"#,
            thread_json(999, 1500, false, None),
            thread_json(301, 2000, false, None)
        ))
        .expect(1)
        .create_async()
        .await;
    let ctx = context(&db, &due.url(), "http://127.0.0.1:9");
    bump_once(&ctx).await;
    due_get.assert_async().await;
    due_post.assert_async().await;
    due_listing.assert_async().await;
    assert_eq!(db.pending_outbox_count().await.expect("outbox"), 1);
    let events = db.due_outbox(now + 1, 10).await.expect("due outbox");
    let payload: EventPayload = serde_json::from_str(&events[0].payload).expect("payload");
    match payload {
        EventPayload::OwnBump {
            pos, pos_before, ..
        } => {
            assert_eq!(pos, Some(2));
            assert_eq!(pos_before, Some(78));
        }
        other => panic!("unexpected payload: {other:?}"),
    }
    let cached = db
        .get_thread(301)
        .await
        .expect("cached thread")
        .expect("row");
    assert_eq!(cached.pos, Some(2));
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
    let _listing = server
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::AllOf(vec![
            mockito::Matcher::UrlEncoded("forum_id".into(), "1039".into()),
            mockito::Matcher::UrlEncoded("page".into(), "1".into()),
            mockito::Matcher::UrlEncoded("limit".into(), "20".into()),
        ]))
        .with_status(200)
        .with_body(format!(
            r#"{{"threads":[{}]}}"#,
            thread_json(302, 2000, false, None)
        ))
        .expect(1)
        .create_async()
        .await;
    let ctx = context(&db, &server.url(), "http://127.0.0.1:9");
    let outcome = manual_bump(&ctx, 302).await.expect("manual bump");
    match outcome {
        ManualBumpOutcome::Bumped { payload } => {
            assert_eq!(payload.kind(), "own_bump");
            match payload {
                EventPayload::OwnBump {
                    pos, pos_before, ..
                } => {
                    assert_eq!(pos, Some(1));
                    assert_eq!(pos_before, None);
                }
                other => panic!("unexpected payload: {other:?}"),
            }
        }
        other => panic!("unexpected outcome: {other:?}"),
    }
    assert_eq!(db.pending_outbox_count().await.expect("outbox"), 0);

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
        .mock("POST", "/botTESTTOKEN/sendRichMessage")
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
    let minute = minute_of_day(now_epoch(), 180);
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
        .mock("POST", "/botTESTTOKEN/sendRichMessage")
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

#[tokio::test]
async fn poller_continues_past_non_rate_limit_errors() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.upsert_subscription(800, WatchEvents::ALL, 10, 1000, now)
        .await
        .expect("sub 800");
    db.upsert_subscription(801, WatchEvents::ALL, 10, 1000, now)
        .await
        .expect("sub 801");

    let mut server = Server::new_async().await;
    let missing = server
        .mock("GET", "/threads/800")
        .with_status(404)
        .with_body(r#"{"errors":["not found"]}"#)
        .expect(1)
        .create_async()
        .await;
    let healthy = server
        .mock("GET", "/threads/801")
        .with_status(200)
        .with_body(format!(
            r#"{{"thread":{}}}"#,
            thread_json(801, 2000, false, None)
        ))
        .expect(1)
        .create_async()
        .await;
    let _posts = server
        .mock("GET", "/posts")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(r#"{"posts":[]}"#)
        .create_async()
        .await;

    let ctx = context(&db, &server.url(), "http://127.0.0.1:9");
    poll_once(&ctx).await.expect("poll");

    missing.assert_async().await;
    healthy.assert_async().await;
    let sub_801 = db.get_subscription(801).await.expect("get").expect("sub");
    assert_eq!(sub_801.cursor_bump_ts, 2000);
    assert_eq!(db.pending_outbox_count().await.expect("outbox"), 1);
}

#[tokio::test]
async fn bumper_honors_retry_after_longer_than_poll_interval() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.add_bump_thread(810, now).await.expect("add 810");

    let mut server = Server::new_async().await;
    let _limited = server
        .mock("GET", "/threads/810")
        .with_status(429)
        .with_header("retry-after", "180")
        .with_body(r#"{"errors":["slow down"]}"#)
        .expect(1)
        .create_async()
        .await;
    let ctx = context(&db, &server.url(), "http://127.0.0.1:9");
    let wait = bump_once(&ctx).await;
    assert!(wait >= 179, "expected wait >= 179, got {wait}");
}

#[tokio::test]
async fn tracker_suppresses_new_thread_alerts_when_track_pages_increases() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.set_setting_validated(KEY_TRACK_PAGES, "1", now)
        .await
        .expect("pages 1");
    db.add_forum(910, "Forum", now).await.expect("forum");
    db.set_forum_alert_new(910, true).await.expect("enable new");

    let mut first = Server::new_async().await;
    let _p1 = first
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(
            r#"{{"threads":[{{"thread_id":900,"node_id":910,"title":"Base","user_id":1,"username":"a","view_url":"https://lolz.team/threads/900/","sticky":false,"discussion_open":true,"discussion_state":"visible","post_date":{now},"last_bump_date":{now},"last_post_id":1,"last_post_date":{now},"reply_count":0,"view_count":5}}]}}"#
        ))
        .create_async()
        .await;
    let ctx1 = context(&db, &first.url(), "http://127.0.0.1:9");
    track_once(&ctx1).await.expect("baseline");

    db.set_setting_validated(KEY_TRACK_PAGES, "2", now)
        .await
        .expect("pages 2");
    let mut second = Server::new_async().await;
    let _p2 = second
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::AllOf(vec![
            mockito::Matcher::UrlEncoded("forum_id".into(), "910".into()),
            mockito::Matcher::UrlEncoded("page".into(), "1".into()),
            mockito::Matcher::UrlEncoded("limit".into(), "20".into()),
        ]))
        .with_status(200)
        .with_body(format!(
            r#"{{"threads":[{{"thread_id":900,"node_id":910,"title":"Base","user_id":1,"username":"a","view_url":"https://lolz.team/threads/900/","sticky":false,"discussion_open":true,"discussion_state":"visible","post_date":{now},"last_bump_date":{now},"last_post_id":1,"last_post_date":{now},"reply_count":0,"view_count":5}}]}}"#
        ))
        .create_async()
        .await;
    let _p2_extra = second
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::AllOf(vec![
            mockito::Matcher::UrlEncoded("forum_id".into(), "910".into()),
            mockito::Matcher::UrlEncoded("page".into(), "2".into()),
            mockito::Matcher::UrlEncoded("limit".into(), "20".into()),
        ]))
        .with_status(200)
        .with_body(format!(
            r#"{{"threads":[{{"thread_id":901,"node_id":910,"title":"Older page 2","user_id":2,"username":"b","view_url":"https://lolz.team/threads/901/","sticky":false,"discussion_open":true,"discussion_state":"visible","post_date":{now},"last_bump_date":{now},"last_post_id":2,"last_post_date":{now},"reply_count":0,"view_count":5}}]}}"#
        ))
        .create_async()
        .await;
    let ctx2 = context(&db, &second.url(), "http://127.0.0.1:9");
    track_once(&ctx2).await.expect("widened cycle");
    assert_eq!(
        db.pending_outbox_count().await.expect("no widening spam"),
        0
    );
}

#[tokio::test]
async fn notifier_rate_limit_blocks_following_events_globally() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    for thread_id in [21_i64, 22] {
        db.enqueue_event(
            &EventPayload::ThreadBumped {
                thread_id,
                title: "T".to_owned(),
                view_url: format!("https://lolz.team/threads/{thread_id}/"),
                forum_id: 1039,
                user_id: 2,
                username: "u".to_owned(),
                bump_ts: now,
            },
            now,
        )
        .await
        .expect("enqueue");
    }
    let mut server = Server::new_async().await;
    let mock = server
        .mock("POST", "/botTESTTOKEN/sendRichMessage")
        .with_status(429)
        .with_body(
            r#"{"ok":false,"error_code":429,"description":"Too Many Requests","parameters":{"retry_after":5}}"#,
        )
        .expect(1)
        .create_async()
        .await;
    let ctx = context(&db, "http://127.0.0.1:9", &server.url());
    notify_once(&ctx).await.expect("first rate limited");
    notify_once(&ctx).await.expect("backoff skips");
    mock.assert_async().await;
    assert_eq!(db.pending_outbox_count().await.expect("pending"), 2);
}

#[tokio::test]
async fn poller_splits_large_reply_batches_into_multiple_digests() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.upsert_subscription(206, WatchEvents::ALL, 0, 2000, now)
        .await
        .expect("subscribe");
    let mut server = Server::new_async().await;
    let _thread_mock = server
        .mock("GET", "/threads/206")
        .with_status(200)
        .with_body(format!(
            r#"{{"thread":{}}}"#,
            thread_json(206, 2000, false, None)
        ))
        .create_async()
        .await;
    let posts: Vec<String> = (1..=15)
        .map(|id| {
            format!(
                r#"{{"post_id":{id},"thread_id":206,"user_id":8,"username":"u","post_date":{id},"message_plain_text":"m{id}","is_first_post":false}}"#
            )
        })
        .collect();
    let _posts_mock = server
        .mock("GET", "/posts")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(r#"{{"posts":[{}]}}"#, posts.join(",")))
        .create_async()
        .await;
    let ctx = context(&db, &server.url(), "http://127.0.0.1:9");
    poll_once(&ctx).await.expect("poll");
    let due = db.due_outbox(now + 1, 10).await.expect("due");
    assert_eq!(due.len(), 2);
    assert_eq!(due[0].dedup_key, "replies:206:10");
    assert_eq!(due[1].dedup_key, "replies:206:15");
    let sub = db.get_subscription(206).await.expect("get").expect("sub");
    assert_eq!(sub.cursor_post_id, 15);
}

#[tokio::test]
async fn poller_does_not_advance_cursor_past_unfetched_posts() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.upsert_subscription(207, WatchEvents::ALL, 10, 2000, now)
        .await
        .expect("subscribe");
    let mut server = Server::new_async().await;
    let _thread = server
        .mock("GET", "/threads/207")
        .with_status(200)
        .with_body(format!(
            r#"{{"thread":{}}}"#,
            thread_json(207, 2000, false, None)
        ))
        .create_async()
        .await;
    let _posts = server
        .mock("GET", "/posts")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(
            r#"{"posts":[
                {"post_id":15,"thread_id":207,"user_id":8,"username":"u","post_date":1800,"message_plain_text":"only one","is_first_post":false}
            ]}"#,
        )
        .create_async()
        .await;
    let ctx = context(&db, &server.url(), "http://127.0.0.1:9");
    poll_once(&ctx).await.expect("poll");
    let sub = db.get_subscription(207).await.expect("get").expect("sub");
    assert_eq!(sub.cursor_post_id, 15);

    let (_dir2, db2) = open_db().await;
    db2.upsert_subscription(208, WatchEvents::ALL, 10, 2000, now)
        .await
        .expect("subscribe");
    let mut empty = Server::new_async().await;
    let _thread = empty
        .mock("GET", "/threads/208")
        .with_status(200)
        .with_body(format!(
            r#"{{"thread":{}}}"#,
            thread_json(208, 2000, false, None)
        ))
        .create_async()
        .await;
    let _posts = empty
        .mock("GET", "/posts")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(r#"{"posts":[]}"#)
        .create_async()
        .await;
    let ctx2 = context(&db2, &empty.url(), "http://127.0.0.1:9");
    poll_once(&ctx2).await.expect("poll");
    let sub2 = db2.get_subscription(208).await.expect("get").expect("sub");
    assert_eq!(sub2.cursor_post_id, 10);
    assert_eq!(db2.pending_outbox_count().await.expect("outbox"), 0);
}

#[tokio::test]
async fn poller_fails_loudly_when_reply_backlog_exceeds_page_limit() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.upsert_subscription(209, WatchEvents::ALL, 0, 2000, now)
        .await
        .expect("subscribe");
    let mut server = Server::new_async().await;
    let _thread = server
        .mock("GET", "/threads/209")
        .with_status(200)
        .with_body(format!(
            r#"{{"thread":{}}}"#,
            thread_json(209, 2000, false, None)
        ))
        .create_async()
        .await;
    let posts: Vec<String> = (100..120)
        .map(|id| {
            format!(
                r#"{{"post_id":{id},"thread_id":209,"user_id":8,"username":"u","post_date":{id},"message_plain_text":"m{id}","is_first_post":false}}"#
            )
        })
        .collect();
    let _posts = server
        .mock("GET", "/posts")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(r#"{{"posts":[{}]}}"#, posts.join(",")))
        .expect(10)
        .create_async()
        .await;
    let ctx = context(&db, &server.url(), "http://127.0.0.1:9");
    poll_once(&ctx).await.expect("poll cycle");
    let error = db
        .get_state(lolz_bot::storage::state::STATE_LAST_POLL_ERROR)
        .await
        .expect("state")
        .unwrap_or_default();
    assert!(error.contains("backlog"), "unexpected error: {error}");
    let sub = db.get_subscription(209).await.expect("get").expect("sub");
    assert_eq!(sub.cursor_post_id, 0);
    assert!(sub.last_polled_at.is_some());
    assert_eq!(db.pending_outbox_count().await.expect("outbox"), 0);
}

#[tokio::test]
async fn tracker_above_alert_fires_for_top_ten_even_below_my_thread() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.set_setting_validated(KEY_TRACK_PAGES, "1", now)
        .await
        .expect("pages");
    db.add_forum(1039, "Forum", now).await.expect("forum");
    db.set_forum_alert_mode(1039, lolz_bot::domain::settings::AlertMode::Above)
        .await
        .expect("above");
    db.add_bump_thread(1001, now).await.expect("own thread");
    let mut first = Server::new_async().await;
    let _baseline = first
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(
            r#"{{"threads":[{},{}]}}"#,
            thread_json(1001, 1000, false, None),
            thread_json(2001, 1000, false, None)
        ))
        .create_async()
        .await;
    let ctx1 = context(&db, &first.url(), "http://127.0.0.1:9");
    track_once(&ctx1).await.expect("baseline");

    let mut second = Server::new_async().await;
    let _bump = second
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(
            r#"{{"threads":[{},{}]}}"#,
            thread_json(1001, 1000, false, None),
            thread_json(2001, 2000, false, None)
        ))
        .create_async()
        .await;
    let ctx2 = context(&db, &second.url(), "http://127.0.0.1:9");
    track_once(&ctx2).await.expect("bump");
    let due = db.due_outbox(now + 1, 10).await.expect("due");
    assert_eq!(due.len(), 1, "top-10 competitor bump did not alert");
    assert_eq!(due[0].dedup_key, "bump:2001:2000");
}

#[tokio::test]
async fn tracker_widening_alerts_new_threads_on_already_tracked_pages() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.set_setting_validated(KEY_TRACK_PAGES, "1", now)
        .await
        .expect("pages 1");
    db.add_forum(1039, "Forum", now).await.expect("forum");
    db.set_forum_alert_new(1039, true)
        .await
        .expect("enable new");
    let mut first = Server::new_async().await;
    let _baseline = first
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(
            r#"{{"threads":[{}]}}"#,
            thread_json(900, 1000, false, None)
        ))
        .create_async()
        .await;
    let ctx1 = context(&db, &first.url(), "http://127.0.0.1:9");
    track_once(&ctx1).await.expect("baseline");

    db.set_setting_validated(KEY_TRACK_PAGES, "2", now)
        .await
        .expect("pages 2");
    let mut second = Server::new_async().await;
    let _page1 = second
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::AllOf(vec![
            mockito::Matcher::UrlEncoded("forum_id".into(), "1039".into()),
            mockito::Matcher::UrlEncoded("page".into(), "1".into()),
            mockito::Matcher::UrlEncoded("limit".into(), "20".into()),
        ]))
        .with_status(200)
        .with_body(format!(
            r#"{{"threads":[{},{}]}}"#,
            thread_json(900, 1000, false, None),
            thread_json(902, 1000, false, None)
        ))
        .create_async()
        .await;
    let _page2 = second
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::AllOf(vec![
            mockito::Matcher::UrlEncoded("forum_id".into(), "1039".into()),
            mockito::Matcher::UrlEncoded("page".into(), "2".into()),
            mockito::Matcher::UrlEncoded("limit".into(), "20".into()),
        ]))
        .with_status(200)
        .with_body(format!(
            r#"{{"threads":[{}]}}"#,
            thread_json(901, 1000, false, None)
        ))
        .create_async()
        .await;
    let ctx2 = context(&db, &second.url(), "http://127.0.0.1:9");
    track_once(&ctx2).await.expect("widened");
    let due = db.due_outbox(now + 1, 10).await.expect("due");
    assert_eq!(due.len(), 1, "unexpected events: {due:?}");
    assert_eq!(due[0].dedup_key, "new_thread:902");
}

#[tokio::test]
async fn tracker_empty_first_listing_still_sets_baseline() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.set_setting_validated(KEY_TRACK_PAGES, "1", now)
        .await
        .expect("pages");
    db.add_forum(1039, "Forum", now).await.expect("forum");
    db.set_forum_alert_new(1039, true)
        .await
        .expect("enable new");
    let mut empty = Server::new_async().await;
    let _mock = empty
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(r#"{"threads":[]}"#)
        .create_async()
        .await;
    let ctx1 = context(&db, &empty.url(), "http://127.0.0.1:9");
    track_once(&ctx1).await.expect("empty baseline");
    assert_eq!(
        db.get_state("forum_baseline:1039").await.expect("state"),
        Some("1".to_owned())
    );

    let mut fresh = Server::new_async().await;
    let _mock = fresh
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_body(format!(
            r#"{{"threads":[{}]}}"#,
            thread_json(501, 1000, false, None)
        ))
        .create_async()
        .await;
    let ctx2 = context(&db, &fresh.url(), "http://127.0.0.1:9");
    track_once(&ctx2).await.expect("first thread");
    let due = db.due_outbox(now + 1, 10).await.expect("due");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].dedup_key, "new_thread:501");
}

#[tokio::test]
async fn manual_bump_clears_stale_cached_position_when_listing_lookup_fails() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    let info = lolz_bot::domain::thread::ThreadInfo::from(
        &serde_json::from_str::<lolz_bot::lolz::models::ThreadDto>(&thread_json(
            304, 1000, true, None,
        ))
        .expect("thread dto"),
    );
    let mut tx = db.begin_immediate().await.expect("tx");
    lolz_bot::storage::Database::upsert_thread_position_tx(&mut tx, &info, 5, 5, now)
        .await
        .expect("seed position");
    tx.commit().await.expect("commit");

    let mut server = Server::new_async().await;
    let _get = server
        .mock("GET", "/threads/304")
        .with_status(200)
        .with_body(format!(
            r#"{{"thread":{}}}"#,
            thread_json(304, 1000, true, None)
        ))
        .expect_at_least(1)
        .create_async()
        .await;
    let _post = server
        .mock("POST", "/threads/304/bump")
        .with_status(200)
        .with_body(r#"{"status":"ok","message":"bumped"}"#)
        .create_async()
        .await;
    let _listing = server
        .mock("GET", "/threads")
        .match_query(mockito::Matcher::Any)
        .with_status(500)
        .with_body(r#"{"errors":["boom"]}"#)
        .create_async()
        .await;
    let ctx = context(&db, &server.url(), "http://127.0.0.1:9");
    let outcome = manual_bump(&ctx, 304).await.expect("manual bump");
    match outcome {
        ManualBumpOutcome::Bumped { payload } => match payload {
            EventPayload::OwnBump {
                pos, pos_before, ..
            } => {
                assert_eq!(pos, None);
                assert_eq!(pos_before, Some(5));
            }
            other => panic!("unexpected payload: {other:?}"),
        },
        other => panic!("unexpected outcome: {other:?}"),
    }
    let cached = db.get_thread(304).await.expect("get").expect("row");
    assert_eq!(cached.pos, None);
    assert_eq!(cached.live_pos, None);
}

#[tokio::test]
async fn bumper_clears_global_error_after_cooldown_recovery() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.add_bump_thread(305, now).await.expect("add");
    let mut failing = Server::new_async().await;
    let _fail = failing
        .mock("GET", "/threads/305")
        .with_status(500)
        .with_body(r#"{"errors":["boom"]}"#)
        .create_async()
        .await;
    let ctx1 = context(&db, &failing.url(), "http://127.0.0.1:9");
    bump_once(&ctx1).await;
    assert!(db
        .get_state(lolz_bot::storage::state::STATE_LAST_BUMP_ERROR)
        .await
        .expect("state")
        .is_some());

    db.update_bump_check(305, Some(now - 1), now, Some("err"))
        .await
        .expect("force due");
    let mut cooling = Server::new_async().await;
    let _cool = cooling
        .mock("GET", "/threads/305")
        .with_status(200)
        .with_body(format!(
            r#"{{"thread":{}}}"#,
            thread_json(305, 1000, false, Some(now + 3600))
        ))
        .create_async()
        .await;
    let ctx2 = context(&db, &cooling.url(), "http://127.0.0.1:9");
    bump_once(&ctx2).await;
    assert!(db
        .get_state(lolz_bot::storage::state::STATE_LAST_BUMP_ERROR)
        .await
        .expect("state")
        .is_none());
}

#[tokio::test]
async fn notifier_honors_long_telegram_retry_after() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    let payload = EventPayload::ThreadBumped {
        thread_id: 3,
        title: "T".to_owned(),
        view_url: "https://lolz.team/threads/3/".to_owned(),
        forum_id: 1039,
        user_id: 2,
        username: "u".to_owned(),
        bump_ts: now,
    };
    db.enqueue_event(&payload, now).await.expect("enqueue");
    let mut server = Server::new_async().await;
    let _mock = server
        .mock("POST", "/botTESTTOKEN/sendRichMessage")
        .with_status(429)
        .with_body(
            r#"{"ok":false,"error_code":429,"description":"Too Many Requests","parameters":{"retry_after":300}}"#,
        )
        .create_async()
        .await;
    let ctx = context(&db, "http://127.0.0.1:9", &server.url());
    notify_once(&ctx).await.expect("rate limited");
    let until = db
        .get_state_i64(lolz_bot::storage::state::STATE_NOTIFIER_BACKOFF_UNTIL)
        .await
        .expect("backoff")
        .expect("value");
    assert!(until >= now + 295, "backoff capped too early: {until}");
    let deferred = db.due_outbox(now + 1, 10).await.expect("due");
    assert!(deferred.is_empty(), "event retried too early");
}

#[tokio::test]
async fn notifier_keeps_error_state_for_permanently_failed_rows() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    sqlx::query(
        "INSERT INTO outbox (dedup_key, kind, payload, created_at, due_at, next_attempt_at) \
         VALUES ('bad', 'new_thread', '{', ?, ?, ?)",
    )
    .bind(now)
    .bind(now)
    .bind(now)
    .execute(db.pool())
    .await
    .expect("insert malformed outbox row");
    db.enqueue_event(
        &EventPayload::ThreadBumped {
            thread_id: 4,
            title: "T".to_owned(),
            view_url: "https://lolz.team/threads/4/".to_owned(),
            forum_id: 1039,
            user_id: 2,
            username: "u".to_owned(),
            bump_ts: now,
        },
        now,
    )
    .await
    .expect("enqueue valid event");
    let mut server = Server::new_async().await;
    let _mock = server
        .mock("POST", "/botTESTTOKEN/sendRichMessage")
        .with_status(200)
        .with_body(
            r#"{"ok":true,"result":{"message_id":1,"date":1,"chat":{"id":1,"type":"private"}}}"#,
        )
        .expect(1)
        .create_async()
        .await;
    let ctx = context(&db, "http://127.0.0.1:9", &server.url());
    notify_once(&ctx).await.expect("notify");
    assert_eq!(db.failed_outbox_count().await.expect("failed"), 1);
    let error = db
        .get_state(lolz_bot::storage::state::STATE_LAST_NOTIFY_ERROR)
        .await
        .expect("state");
    assert_eq!(error.as_deref(), Some("invalid outbox payload"));
    assert_eq!(db.pending_outbox_count().await.expect("pending"), 0);
}
