mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{
    callback_update, message_update, read_log, spawn_bot, stop_bot, wait_exit, wait_until,
    write_env_file, FakeTelegram, HttpResponse, TestServer, ADMIN_ID,
};
use lolz_bot::domain::settings::{KEY_PM_ALERTS, KEY_TRACK_PAGES};
use lolz_bot::domain::subscription::WatchEvents;
use lolz_bot::storage::pm::PmConversationUpdate;
use lolz_bot::storage::state::{STATE_PM_BASELINED, STATE_TG_OFFSET};
use lolz_bot::storage::{now_epoch, Database};
use serde_json::{json, Value};

fn respond(value: Value) -> HttpResponse {
    HttpResponse::json(200, value.to_string())
}

fn conversation_json(
    conversation_id: i64,
    title: &str,
    update_date: i64,
    unread: i64,
    is_group: i64,
    message_count: i64,
) -> Value {
    json!({
        "conversation_id": conversation_id,
        "conversation_title": title,
        "creator_user_id": 9,
        "creator_username": "buyer",
        "conversation_create_date": 100,
        "conversation_update_date": update_date,
        "conversation_last_read_date": 0,
        "conversation_online_count": 1,
        "is_starred": 0,
        "is_group": is_group,
        "is_unread": unread,
        "conversation_message_count": message_count,
        "conversation_is_new": false,
        "conversation_is_open": true,
        "conversation_is_deleted": false,
        "recipient": {"user_id": 9, "username": "buyer"},
        "recipients": [],
        "links": {
            "permalink": format!("https://lolz.team/conversations/{conversation_id}/"),
            "detail": "",
            "messages": "",
            "avatar": ""
        }
    })
}

fn message_json(id: i64, unread: i64, username: &str, text: &str) -> Value {
    json!({
        "message_id": id,
        "conversation_id": 123,
        "creator_user_id": 9,
        "creator_username": username,
        "message_create_date": 1_700_000_000_i64 + id,
        "message_is_unread": unread,
        "message_is_system": false,
        "message_edit_date": 0,
        "message_body": "",
        "message_body_plain_text": text
    })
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
async fn e2e_commands_callbacks_and_private_messages() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("bot.db");
    {
        let db = Database::connect(&db_path).await.expect("seed db");
        let now = now_epoch();
        db.set_setting_validated(KEY_PM_ALERTS, "off", now)
            .await
            .expect("disable background pm polling");
        db.close().await;
    }

    let telegram = FakeTelegram::start();
    telegram.push_update(message_update(1, ADMIN_ID, ADMIN_ID, "/menu"));
    telegram.push_update(message_update(2, 999, 999, "/menu"));
    telegram.push_update(message_update(3, ADMIN_ID, ADMIN_ID, "/status"));
    telegram.push_update(message_update(4, ADMIN_ID, ADMIN_ID, "/pm"));
    telegram.push_update(message_update(5, ADMIN_ID, ADMIN_ID, "/pm show 123"));
    telegram.push_update(message_update(
        6,
        ADMIN_ID,
        ADMIN_ID,
        "/pm reply 123 Привет из e2e",
    ));
    telegram.push_update(message_update(7, ADMIN_ID, ADMIN_ID, "/pm read 123"));
    telegram.push_update(message_update(
        8,
        ADMIN_ID,
        ADMIN_ID,
        "/pm start @buyer Первое сообщение",
    ));
    telegram.push_update(callback_update(9, ADMIN_ID, ADMIN_ID, "status"));
    telegram.push_update(callback_update(10, ADMIN_ID, ADMIN_ID, "pmshow:123"));
    telegram.push_update(callback_update(11, 999, 999, "status"));

    let lolz = TestServer::start(Arc::new(|request| {
        let path = request.path.split('?').next().unwrap_or_default();
        match (request.method.as_str(), path) {
            ("GET", "/conversations") => respond(json!({
                "conversations": [
                    conversation_json(123, "Deal", 1_700_000_100, 1, 0, 2),
                    conversation_json(124, "Group", 1_700_000_050, 0, 1, 5)
                ]
            })),
            ("GET", "/conversations/123") => respond(json!({
                "conversation": conversation_json(123, "Deal", 1_700_000_100, 1, 0, 2)
            })),
            ("GET", "/conversations/123/messages") => respond(json!({
                "messages": [
                    message_json(52, 0, "owner", "Второе"),
                    message_json(51, 1, "buyer", "Приветствие")
                ]
            })),
            ("POST", "/conversations/123/messages") => {
                let body = request.json();
                let text = body
                    .get("message_body")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                respond(json!({
                    "message": {
                        "message_id": 60,
                        "conversation_id": 123,
                        "creator_user_id": 1,
                        "creator_username": "owner",
                        "message_create_date": 1_700_000_200_i64,
                        "message_is_unread": 0,
                        "message_is_system": false,
                        "message_edit_date": 0,
                        "message_body": text,
                        "message_body_plain_text": text
                    }
                }))
            }
            ("POST", "/conversations/123/read") => respond(json!({
                "status": "ok",
                "message": "Changes Saved"
            })),
            ("GET", "/users/find") => respond(json!({
                "users": [
                    {"user_id": 10, "username": "buyer2"},
                    {"user_id": 9, "username": "buyer"}
                ]
            })),
            ("POST", "/conversations/start") => {
                let body = request.json();
                assert_eq!(body.get("user_id").and_then(Value::as_i64), Some(9));
                respond(json!({
                    "conversation": conversation_json(123, "Deal", 1_700_000_200, 0, 0, 3)
                }))
            }
            _ => HttpResponse::json(404, r#"{"errors":["not found"]}"#),
        }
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
        sends >= 7 && edits >= 2 && answers >= 3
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
    assert_eq!(sends.len(), 7, "unexpected sends: {sends:?}");
    assert!(sends
        .iter()
        .all(|body| { body.get("chat_id").and_then(Value::as_i64) == Some(ADMIN_ID) }));
    let texts = telegram.sent_texts();
    let has = |needle: &str| texts.iter().any(|text| text.contains(needle));
    assert!(has("lolz-bot"), "menu send missing: {texts:?}");
    assert!(has("Статус"), "status send missing: {texts:?}");
    assert!(has("Диалоги"), "pm list send missing: {texts:?}");
    assert!(has("непрочитано"), "unread marker missing: {texts:?}");
    assert!(has("Приветствие"), "pm show send missing: {texts:?}");
    assert!(
        has("Сообщение отправлено"),
        "pm reply send missing: {texts:?}"
    );
    assert!(
        has("отмечен прочитанным"),
        "pm read send missing: {texts:?}"
    );
    assert!(
        has("Диалог с <b>buyer</b>"),
        "pm start send missing: {texts:?}"
    );

    let edits = telegram
        .requests()
        .into_iter()
        .filter(|request| request.path.ends_with("/editMessageText"))
        .map(|request| request.json())
        .collect::<Vec<_>>();
    let edits_status = edits.iter().any(|body| {
        body.get("text")
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains("Статус"))
    });
    let edits_pm = edits.iter().any(|body| {
        body.get("text")
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains("Диалог · Deal"))
    });
    assert!(edits_status, "status callback did not edit the message");
    assert!(edits_pm, "pm callback did not edit the message");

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

    let lolz_requests = lolz.requests();
    let sent_messages = lolz_requests
        .iter()
        .filter(|request| {
            request.method == "POST"
                && request.path.split('?').next() == Some("/conversations/123/messages")
        })
        .map(|request| request.json())
        .collect::<Vec<_>>();
    let bodies = sent_messages
        .iter()
        .filter_map(|body| body.get("message_body").and_then(Value::as_str))
        .collect::<Vec<_>>();
    assert!(
        bodies.contains(&"Привет из e2e"),
        "reply missing: {bodies:?}"
    );
    assert!(
        bodies.contains(&"Первое сообщение"),
        "start message missing: {bodies:?}"
    );
    assert!(lolz_requests
        .iter()
        .any(|request| { request.method == "POST" && request.path == "/conversations/123/read" }));
    assert!(lolz_requests
        .iter()
        .any(|request| { request.method == "POST" && request.path == "/conversations/start" }));

    let db = Database::connect(&db_path).await.expect("reopen db");
    assert_eq!(
        db.get_state_i64(STATE_TG_OFFSET).await.expect("offset"),
        Some(12)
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
        db.set_state(STATE_PM_BASELINED, "1", now)
            .await
            .expect("pm baseline flag");
        let mut tx = db.begin_immediate().await.expect("tx");
        Database::upsert_pm_conversation_tx(
            &mut tx,
            &PmConversationUpdate {
                conversation_id: 123,
                title: "Deal".to_owned(),
                is_group: false,
                last_message_id: 50,
                last_update_date: 1000,
            },
            now,
        )
        .await
        .expect("pm cursor");
        tx.commit().await.expect("commit");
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
            ("GET", "/conversations") => respond(json!({
                "conversations": [conversation_json(123, "Deal", 2000, 1, 0, 3)]
            })),
            ("GET", "/conversations/123/messages") => respond(json!({
                "messages": [
                    message_json(51, 1, "buyer", "Личное сообщение"),
                    message_json(50, 0, "buyer", "старое")
                ]
            })),
            _ => HttpResponse::json(404, r#"{"errors":["not found"]}"#),
        }
    }));

    let env_path = write_env_file(dir.path(), &telegram.base_url(), &lolz.base_url(), &db_path);
    let (child, log_path) = spawn_bot(dir.path(), &env_path, "serve");

    let delivered = wait_until(Duration::from_secs(10), || telegram.sends().len() >= 3);
    std::thread::sleep(Duration::from_millis(150));
    let status = stop_bot(child, &log_path);
    assert!(
        delivered,
        "notifier did not deliver 3 events; sent={:?}, lolz={:?}, log:\n{}",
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
    assert_eq!(texts.len(), 3, "unexpected sends: {texts:?}");
    let has = |needle: &str| texts.iter().any(|text| text.contains(needle));
    assert!(has("Тема поднята"), "own bump missing: {texts:?}");
    assert!(has("Новые ответы"), "replies missing: {texts:?}");
    assert!(has("Новое сообщение"), "pm missing: {texts:?}");
    assert!(has("Личное сообщение"), "pm text missing: {texts:?}");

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
    let pm_row = db
        .get_pm_conversation(123)
        .await
        .expect("pm row")
        .expect("row");
    assert_eq!(pm_row.last_message_id, 51);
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
