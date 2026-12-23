mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{
    callback_update, message_update, read_log, spawn_bot, stop_bot, wait_exit, wait_until,
    write_env_file, FakeTelegram, HttpResponse, TestServer, ADMIN_ID,
};
use lolz_bot::domain::i18n::Lang;
use lolz_bot::domain::settings::KEY_TRACK_PAGES;
use lolz_bot::domain::subscription::WatchEvents;
use lolz_bot::storage::state::STATE_TG_OFFSET;
use lolz_bot::storage::{now_epoch, Database};
use serde_json::{json, Value};

fn respond(value: Value) -> HttpResponse {
    HttpResponse::json(200, value.to_string())
}

fn thread_json(
    thread_id: i64,
    title: &str,
    last_bump_date: i64,
    last_post_id: i64,
    bump_can: bool,
) -> Value {
    json!({
        "thread_id": thread_id,
        "node_id": 1039,
        "title": title,
        "user_id": 7,
        "username": "owner",
        "view_url": format!("https://lolz.team/threads/{thread_id}/"),
        "sticky": false,
        "discussion_open": true,
        "discussion_state": "visible",
        "post_date": 1_700_000_000_i64,
        "last_bump_date": last_bump_date,
        "last_post_id": last_post_id,
        "last_post_date": 1_700_000_000_i64,
        "reply_count": 2,
        "view_count": 10,
        "bump": {
            "can": bump_can,
            "available_count": 0,
            "error": if bump_can { Value::Null } else { json!("wait") },
            "next_available_time": Value::Null
        }
    })
}

#[tokio::test]
async fn e2e_commands_callbacks_and_access_control() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("bot.db");

    let telegram = FakeTelegram::start();
    telegram.push_update(message_update(1, ADMIN_ID, ADMIN_ID, "/menu"));
    telegram.push_update(message_update(2, 999, 999, "/menu"));
    telegram.push_update(message_update(3, ADMIN_ID, ADMIN_ID, "/status"));
    telegram.push_update(message_update(4, ADMIN_ID, ADMIN_ID, "/pm"));
    telegram.push_update(callback_update(5, ADMIN_ID, ADMIN_ID, "status"));
    telegram.push_update(callback_update(6, 999, 999, "status"));

    let lolz = TestServer::start(Arc::new(|_| {
        HttpResponse::json(404, r#"{"errors":["not found"]}"#)
    }));

    let env_path = write_env_file(dir.path(), &telegram.base_url(), &lolz.base_url(), &db_path);
    let (child, log_path) = spawn_bot(dir.path(), &env_path, "serve");

    let ready = wait_until(Duration::from_secs(10), || {
        let sends = telegram.sends().len();
        let edits = telegram
            .requests()
            .iter()
            .filter(|request| request.path.ends_with("/editMessageText"))
            .count();
        let answers = telegram
            .requests()
            .iter()
            .filter(|request| request.path.ends_with("/answerCallbackQuery"))
            .count();
        sends >= 3 && edits >= 1 && answers >= 2
    });
    let status = stop_bot(child, &log_path);
    assert!(
        ready,
        "bot did not finish scripted updates; sends={:?}, log:\n{}",
        telegram.sent_texts(),
        read_log(&log_path)
    );
    assert!(
        status.success(),
        "bot exited with {status}; log:\n{}",
        read_log(&log_path)
    );

    let sends = telegram.sends();
    assert_eq!(sends.len(), 3, "unexpected sends: {sends:?}");
    assert!(sends
        .iter()
        .all(|body| { body.get("chat_id").and_then(Value::as_i64) == Some(ADMIN_ID) }));
    let texts = telegram.sent_texts();
    let has = |needle: &str| texts.iter().any(|text| text.contains(needle));
    assert!(has("lolz-bot"), "menu send missing: {texts:?}");
    assert!(has("Статус"), "status send missing: {texts:?}");
    assert!(
        has("Неизвестная команда") && has("/pm"),
        "removed pm command still handled: {texts:?}"
    );
    assert!(
        !texts.iter().any(|text| text.contains("Диалоги")),
        "pm UI still present: {texts:?}"
    );

    let edits = telegram
        .requests()
        .into_iter()
        .filter(|request| request.path.ends_with("/editMessageText"))
        .map(|request| request.json())
        .collect::<Vec<_>>();
    assert_eq!(edits.len(), 1, "unexpected edits: {edits:?}");
    let status_text = edits[0]
        .get("rich_message")
        .and_then(|rm| rm.get("html"))
        .and_then(Value::as_str)
        .expect("status html");
    assert!(status_text.contains("Статус"));
    assert!(!status_text.contains("Диалоги") && !status_text.contains("Личные"));

    let answers = telegram
        .server
        .requests()
        .into_iter()
        .filter(|request| request.path.ends_with("/answerCallbackQuery"))
        .map(|request| request.json())
        .collect::<Vec<_>>();
    assert!(answers
        .iter()
        .any(|body| { body.get("text").and_then(Value::as_str) == Some("Нет доступа") }));
    assert!(
        lolz.requests().is_empty(),
        "command handling unexpectedly called lolz api: {:?}",
        lolz.requests()
            .iter()
            .map(|request| format!("{} {}", request.method, request.path))
            .collect::<Vec<_>>()
    );

    let db = Database::connect(&db_path).await.expect("reopen db");
    assert_eq!(
        db.get_state_i64(STATE_TG_OFFSET).await.expect("offset"),
        Some(7)
    );
    db.close().await;
}

#[tokio::test]
async fn e2e_background_jobs_deliver_events_once() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("bot.db");
    let now = now_epoch();
    {
        let db = Database::connect(&db_path).await.expect("seed db");
        db.set_setting_validated(KEY_TRACK_PAGES, "1", now)
            .await
            .expect("track pages");
        db.add_forum(1039, "Free", now).await.expect("forum");
        db.upsert_subscription(500, WatchEvents::ALL, 55, 1000, now)
            .await
            .expect("subscription");
        db.add_bump_thread(600, now).await.expect("bump thread");
        db.close().await;
    }

    let telegram = FakeTelegram::start();
    let lolz = TestServer::start(Arc::new(|request| {
        let path = request.path.split('?').next().unwrap_or_default();
        match (request.method.as_str(), path) {
            ("GET", "/threads") => respond(json!({
                "threads": [thread_json(500, "My thread", 1000, 60, false)]
            })),
            ("GET", "/threads/500") => respond(json!({
                "thread": thread_json(500, "My thread", 1000, 60, false)
            })),
            ("GET", "/threads/600") => respond(json!({
                "thread": thread_json(600, "Bump me", 1000, 70, true)
            })),
            ("POST", "/threads/600/bump") => {
                respond(json!({"status": "ok", "message": "Thread bumped"}))
            }
            ("GET", "/posts") => respond(json!({
                "posts": [{
                    "post_id": 60,
                    "thread_id": 500,
                    "user_id": 8,
                    "username": "carol",
                    "post_date": 1_700_000_100_i64,
                    "message_plain_text": "Новый ответ",
                    "is_first_post": false
                }]
            })),
            _ => HttpResponse::json(404, r#"{"errors":["not found"]}"#),
        }
    }));

    let env_path = write_env_file(dir.path(), &telegram.base_url(), &lolz.base_url(), &db_path);
    let (child, log_path) = spawn_bot(dir.path(), &env_path, "serve");

    let delivered = wait_until(Duration::from_secs(10), || telegram.sends().len() >= 2);
    std::thread::sleep(Duration::from_millis(150));
    let status = stop_bot(child, &log_path);
    assert!(
        delivered,
        "notifier did not deliver 2 events; sent={:?}, lolz={:?}, log:\n{}",
        telegram.sent_texts(),
        lolz.requests()
            .iter()
            .map(|request| format!("{} {}", request.method, request.path))
            .collect::<Vec<_>>(),
        read_log(&log_path)
    );
    assert!(
        status.success(),
        "bot exited with {status}; log:\n{}",
        read_log(&log_path)
    );

    let texts = telegram.sent_texts();
    assert_eq!(texts.len(), 2, "unexpected sends: {texts:?}");
    let has = |needle: &str| texts.iter().any(|text| text.contains(needle));
    assert!(has("Тема поднята"), "own bump missing: {texts:?}");
    assert!(has("Новые ответы"), "replies missing: {texts:?}");
    assert!(
        !texts.iter().any(|text| text.contains("Личное сообщение")),
        "pm event still delivered: {texts:?}"
    );

    let lolz_requests = lolz.requests();
    assert!(lolz_requests
        .iter()
        .any(|request| { request.method == "POST" && request.path == "/threads/600/bump" }));

    let db = Database::connect(&db_path).await.expect("reopen db");
    assert_eq!(db.pending_outbox_count().await.expect("pending"), 0);
    assert!(db
        .due_outbox(now + 100_000, 50)
        .await
        .expect("due")
        .is_empty());
    let bump_row = db
        .get_bump_thread(600)
        .await
        .expect("bump row")
        .expect("row");
    assert!(bump_row.last_bump_at.is_some());
    let subscription = db
        .get_subscription(500)
        .await
        .expect("subscription")
        .expect("row");
    assert_eq!(subscription.cursor_post_id, 60);
    db.close().await;
}

#[tokio::test]
async fn e2e_check_command_validates_and_fails_loudly() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("check.db");
    let telegram = FakeTelegram::start();
    let lolz = TestServer::start(Arc::new(|request| {
        let path = request.path.split('?').next().unwrap_or_default();
        if request.method == "GET" && path == "/threads" {
            return respond(json!({"threads": []}));
        }
        HttpResponse::json(404, r#"{"errors":["not found"]}"#)
    }));
    let env_path = write_env_file(dir.path(), &telegram.base_url(), &lolz.base_url(), &db_path);
    let (child, log_path) = spawn_bot(dir.path(), &env_path, "check");
    let status = wait_exit(child, &log_path, Duration::from_secs(10));
    assert!(
        status.success(),
        "check failed with {status}; log:\n{}",
        read_log(&log_path)
    );
    assert!(telegram
        .requests()
        .iter()
        .any(|request| request.path.ends_with("/getMe")));
    assert!(lolz
        .requests()
        .iter()
        .any(|request| request.method == "GET" && request.path.starts_with("/threads")));

    let bad_dir = tempfile::tempdir().expect("temp dir");
    let bad_db = bad_dir.path().join("check.db");
    let unauthorized = TestServer::start(Arc::new(|_| {
        HttpResponse::json(
            401,
            r#"{"ok":false,"error_code":401,"description":"Unauthorized"}"#,
        )
    }));
    let bad_env = write_env_file(
        bad_dir.path(),
        &unauthorized.base_url(),
        &lolz.base_url(),
        &bad_db,
    );
    let (bad_child, bad_log) = spawn_bot(bad_dir.path(), &bad_env, "check");
    let bad_status = wait_exit(bad_child, &bad_log, Duration::from_secs(10));
    assert!(!bad_status.success(), "check should fail on 401 token");
    assert!(
        read_log(&bad_log).contains("telegram rejected the bot token"),
        "unexpected log:\n{}",
        read_log(&bad_log)
    );
}

#[tokio::test]
async fn e2e_onboarding_selects_language_then_memo_then_menu() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("onboarding.db");
    let telegram = FakeTelegram::start();
    telegram.push_update(message_update(1, ADMIN_ID, ADMIN_ID, "/start"));
    telegram.push_update(callback_update(2, ADMIN_ID, ADMIN_ID, "lang:en"));
    telegram.push_update(callback_update(3, ADMIN_ID, ADMIN_ID, "onboard:ok"));
    let lolz = TestServer::start(Arc::new(|_| {
        HttpResponse::json(404, r#"{"errors":["not found"]}"#)
    }));
    let env_path = write_env_file(dir.path(), &telegram.base_url(), &lolz.base_url(), &db_path);
    let (child, log_path) = spawn_bot(dir.path(), &env_path, "serve");
    let ready = wait_until(Duration::from_secs(10), || {
        let edits = telegram
            .requests()
            .iter()
            .filter(|request| request.path.ends_with("/editMessageText"))
            .count();
        !telegram.sends().is_empty() && edits >= 2
    });
    let status = stop_bot(child, &log_path);
    assert!(
        ready,
        "onboarding flow did not finish; sends={:?}, log:\n{}",
        telegram.sent_texts(),
        read_log(&log_path)
    );
    assert!(
        status.success(),
        "bot exited with {status}; log:\n{}",
        read_log(&log_path)
    );

    let sends = telegram.sent_texts();
    assert_eq!(sends.len(), 1, "unexpected sends: {sends:?}");
    assert!(sends[0].contains("Выберите язык интерфейса"));
    assert!(!sends[0].contains("LOLZ_API_TOKEN"));

    let edits: Vec<Value> = telegram
        .requests()
        .into_iter()
        .filter(|request| request.path.ends_with("/editMessageText"))
        .map(|request| request.json())
        .collect();
    assert_eq!(edits.len(), 2, "unexpected edits: {edits:?}");
    let memo = edits[0]
        .get("rich_message")
        .and_then(|rich| rich.get("html"))
        .and_then(Value::as_str)
        .expect("memo html");
    assert!(memo.contains("LOLZ_API_TOKEN"));
    assert!(memo.contains("lolz.live/account/api"));
    let menu = edits[1]
        .get("rich_message")
        .and_then(|rich| rich.get("html"))
        .and_then(Value::as_str)
        .expect("menu html");
    assert!(menu.contains("Auto-bump: <b>0</b>"), "menu html: {menu}");

    let db = Database::connect(&db_path).await.expect("reopen db");
    assert_eq!(
        db.runtime_settings().await.expect("settings").lang,
        Lang::En
    );
    db.close().await;
}

#[tokio::test]
async fn e2e_auto_bump_add_via_button_dialogue() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("bump_add.db");
    let telegram = FakeTelegram::start();
    telegram.push_update(callback_update(1, ADMIN_ID, ADMIN_ID, "badd"));
    telegram.push_update(message_update(
        2,
        ADMIN_ID,
        ADMIN_ID,
        "https://lolz.team/threads/1001/",
    ));
    let lolz = TestServer::start(Arc::new(|request| {
        let path = request.path.split('?').next().unwrap_or_default();
        if request.method == "GET" && path == "/threads/1001" {
            return respond(json!({
                "thread": thread_json(1001, "Thread 1001", 1000, 60, true)
            }));
        }
        HttpResponse::json(404, r#"{"errors":["not found"]}"#)
    }));
    let env_path = write_env_file(dir.path(), &telegram.base_url(), &lolz.base_url(), &db_path);
    let (child, log_path) = spawn_bot(dir.path(), &env_path, "serve");
    let ready = wait_until(Duration::from_secs(10), || {
        let edits = telegram
            .requests()
            .iter()
            .filter(|request| request.path.ends_with("/editMessageText"))
            .count();
        edits >= 1 && !telegram.sent_texts().is_empty()
    });
    let status = stop_bot(child, &log_path);
    assert!(
        ready,
        "auto-bump dialogue did not finish; sends={:?}, log:\n{}",
        telegram.sent_texts(),
        read_log(&log_path)
    );
    assert!(
        status.success(),
        "bot exited with {status}; log:\n{}",
        read_log(&log_path)
    );

    let edits: Vec<Value> = telegram
        .requests()
        .into_iter()
        .filter(|request| request.path.ends_with("/editMessageText"))
        .map(|request| request.json())
        .collect();
    let prompt = edits[0]
        .get("rich_message")
        .and_then(|rich| rich.get("html"))
        .and_then(Value::as_str)
        .expect("prompt html");
    assert!(prompt.contains("Отправьте ссылку или ID темы"));

    let sends = telegram.sent_texts();
    assert!(
        sends.iter().any(|text| text.contains("Thread 1001")),
        "detail card missing: {sends:?}"
    );
    let db = Database::connect(&db_path).await.expect("reopen db");
    assert!(db.get_bump_thread(1001).await.expect("bump row").is_some());
    assert!(db
        .get_state(lolz_bot::storage::state::STATE_DIALOGUE)
        .await
        .expect("dialogue state")
        .is_none());
    db.close().await;
}

#[tokio::test]
async fn e2e_forums_subscriptions_and_timezone_fsm() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("fsm.db");
    let telegram = FakeTelegram::start();
    telegram.push_update(callback_update(1, ADMIN_ID, ADMIN_ID, "fadd"));
    telegram.push_update(message_update(2, ADMIN_ID, ADMIN_ID, "1039"));
    telegram.push_update(callback_update(3, ADMIN_ID, ADMIN_ID, "sadd"));
    telegram.push_update(message_update(
        4,
        ADMIN_ID,
        ADMIN_ID,
        "https://lolz.team/threads/1001/",
    ));
    telegram.push_update(callback_update(5, ADMIN_ID, ADMIN_ID, "tz:240"));
    let lolz = TestServer::start(Arc::new(|request| {
        let path = request.path.split('?').next().unwrap_or_default();
        match (request.method.as_str(), path) {
            ("GET", "/forums/1039") => {
                respond(json!({"forum": {"node_id": 1039, "title": "Free dev"}}))
            }
            ("GET", "/threads/1001") => respond(json!({
                "thread": thread_json(1001, "Thread 1001", 1000, 60, true)
            })),
            _ => HttpResponse::json(404, r#"{"errors":["not found"]}"#),
        }
    }));
    let env_path = write_env_file(dir.path(), &telegram.base_url(), &lolz.base_url(), &db_path);
    let (child, log_path) = spawn_bot(dir.path(), &env_path, "serve");
    let ready = wait_until(Duration::from_secs(10), || {
        let edits = telegram
            .requests()
            .iter()
            .filter(|request| request.path.ends_with("/editMessageText"))
            .count();
        edits >= 3 && telegram.sent_texts().len() >= 2
    });
    let status = stop_bot(child, &log_path);
    assert!(
        ready,
        "FSM flow did not finish; sends={:?}, log:\n{}",
        telegram.sent_texts(),
        read_log(&log_path)
    );
    assert!(
        status.success(),
        "bot exited with {status}; log:\n{}",
        read_log(&log_path)
    );

    let sends = telegram.sent_texts();
    assert!(sends.iter().any(|text| text.contains("Free dev")));
    assert!(sends.iter().any(|text| text.contains("Thread 1001")));
    let edits: Vec<Value> = telegram
        .requests()
        .into_iter()
        .filter(|request| request.path.ends_with("/editMessageText"))
        .map(|request| request.json())
        .collect();
    let last_html = edits
        .last()
        .and_then(|body| body.get("rich_message"))
        .and_then(|rich| rich.get("html"))
        .and_then(Value::as_str)
        .expect("settings html");
    assert!(
        last_html.contains("UTC+04:00"),
        "settings html: {last_html}"
    );

    let db = Database::connect(&db_path).await.expect("reopen db");
    assert!(db.get_forum(1039).await.expect("forum").is_some());
    assert!(db
        .get_subscription(1001)
        .await
        .expect("subscription")
        .is_some());
    assert_eq!(
        db.runtime_settings()
            .await
            .expect("settings")
            .utc_offset_min,
        240
    );
    db.close().await;
}

#[tokio::test]
async fn e2e_dialogue_errors_cancel_idempotency_and_explicit_watch() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("fsm_errors.db");
    let telegram = FakeTelegram::start();
    telegram.push_update(callback_update(1, ADMIN_ID, ADMIN_ID, "badd"));
    telegram.push_update(message_update(2, ADMIN_ID, ADMIN_ID, "not-a-thread"));
    telegram.push_update(callback_update(3, ADMIN_ID, ADMIN_ID, "menu"));
    telegram.push_update(message_update(4, ADMIN_ID, ADMIN_ID, "hello"));
    telegram.push_update(callback_update(5, ADMIN_ID, ADMIN_ID, "badd"));
    telegram.push_update(callback_update(6, ADMIN_ID, ADMIN_ID, "dlgcancel:badd"));
    telegram.push_update(callback_update(7, ADMIN_ID, ADMIN_ID, "dlgcancel:badd"));
    telegram.push_update(callback_update(8, ADMIN_ID, ADMIN_ID, "watch:1001:1"));
    telegram.push_update(callback_update(9, ADMIN_ID, ADMIN_ID, "watch:1001:1"));
    let lolz = TestServer::start(Arc::new(|request| {
        let path = request.path.split('?').next().unwrap_or_default();
        if request.method == "GET" && path == "/threads/1001" {
            return respond(json!({
                "thread": thread_json(1001, "Thread 1001", 1000, 60, true)
            }));
        }
        HttpResponse::json(404, r#"{"errors":["not found"]}"#)
    }));
    let env_path = write_env_file(dir.path(), &telegram.base_url(), &lolz.base_url(), &db_path);
    let (child, log_path) = spawn_bot(dir.path(), &env_path, "serve");
    let ready = wait_until(Duration::from_secs(15), || {
        let sends = telegram.sends().len();
        let edits = telegram
            .requests()
            .iter()
            .filter(|request| request.path.ends_with("/editMessageText"))
            .count();
        sends >= 2 && edits >= 7
    });
    std::thread::sleep(Duration::from_millis(150));
    let status = stop_bot(child, &log_path);
    assert!(
        ready,
        "FSM callback flow did not finish; sends={:?}, edits={}, log:\n{}",
        telegram.sent_texts(),
        telegram
            .requests()
            .iter()
            .filter(|request| request.path.ends_with("/editMessageText"))
            .count(),
        read_log(&log_path)
    );
    assert!(
        status.success(),
        "bot exited with {status}; log:\n{}",
        read_log(&log_path)
    );

    let sends = telegram.sends();
    let send_texts = telegram.sent_texts();
    assert!(
        send_texts[0].contains("Ошибка:") && send_texts[0].contains("автобамп"),
        "input error prompt missing: {send_texts:?}"
    );
    let cancel_button = sends[0]
        .get("reply_markup")
        .and_then(|markup| markup.get("inline_keyboard"))
        .and_then(|rows| rows.get(0))
        .and_then(|row| row.get(0));
    assert_eq!(
        cancel_button
            .and_then(|button| button.get("callback_data"))
            .and_then(Value::as_str),
        Some("dlgcancel:badd"),
        "error reply lost its cancel button: {:?}",
        sends[0]
    );
    assert!(
        send_texts
            .get(1)
            .is_some_and(|text| text.contains("Не понял сообщение")),
        "dialogue was not cleared by menu callback: {send_texts:?}"
    );

    let edits: Vec<String> = telegram
        .requests()
        .into_iter()
        .filter(|request| request.path.ends_with("/editMessageText"))
        .filter_map(|request| {
            request
                .json()
                .get("rich_message")
                .and_then(|rich| rich.get("html"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    assert!(edits.len() >= 7, "unexpected edits: {edits:?}");
    assert!(edits[3].contains("Автобамп") && !edits[3].contains("lolz-bot ·"));
    assert!(edits[4].contains("Автобамп") && !edits[4].contains("lolz-bot ·"));
    assert!(edits[5].contains("Thread 1001"));
    assert!(edits[6].contains("Thread 1001"));

    let db = Database::connect(&db_path).await.expect("reopen db");
    assert!(db
        .get_state(lolz_bot::storage::state::STATE_DIALOGUE)
        .await
        .expect("dialogue state")
        .is_none());
    assert!(db
        .get_subscription(1001)
        .await
        .expect("subscription")
        .is_some());
    db.close().await;
}
