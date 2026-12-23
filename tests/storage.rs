use lolz_bot::domain::event::{EventPayload, ReplyPreview};
use lolz_bot::domain::settings::{AlertMode, KEY_QUIET_HOURS, KEY_TRACK_PAGES};
use lolz_bot::domain::subscription::WatchEvents;
use lolz_bot::domain::thread::ThreadInfo;
use lolz_bot::storage::state::{STATE_LAST_POLL_AT, STATE_TG_OFFSET};
use lolz_bot::storage::threads::BumpEventInput;
use lolz_bot::storage::{now_epoch, Database};
use tempfile::TempDir;

async fn open_db() -> (TempDir, Database) {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = Database::connect(&dir.path().join("test.db"))
        .await
        .expect("connect database");
    (dir, db)
}

fn sample_thread(thread_id: i64, bump_ts: i64) -> ThreadInfo {
    ThreadInfo {
        thread_id,
        forum_id: 1039,
        author_id: 42,
        author_name: "alice".to_owned(),
        title: format!("Thread {thread_id}"),
        view_url: format!("https://lolz.team/threads/{thread_id}/"),
        sticky: false,
        is_open: true,
        post_date: 1000,
        last_bump_date: bump_ts,
        last_post_id: 900,
        last_post_date: bump_ts,
        reply_count: 3,
        view_count: 50,
        bump_can: true,
        bump_next_available: None,
        bump_error: None,
    }
}

#[tokio::test]
async fn runtime_settings_use_defaults_and_validated_updates() {
    let (_dir, db) = open_db().await;
    let defaults = db.runtime_settings().await.expect("defaults");
    assert_eq!(defaults.sub_poll_interval_sec, 180);
    assert_eq!(defaults.track_interval_sec, 300);
    assert_eq!(defaults.track_pages, 3);
    assert_eq!(defaults.bump_poll_interval_sec, 60);
    assert_eq!(defaults.quiet_hours, None);
    assert!(!defaults.paused);
    assert_eq!(defaults.lang, lolz_bot::domain::i18n::Lang::Ru);

    let now = now_epoch();
    let normalized = db
        .set_setting_validated(KEY_QUIET_HOURS, "23:00-9:00", now)
        .await
        .expect("valid quiet hours");
    assert_eq!(normalized, "23:00-09:00");
    assert!(db
        .set_setting_validated(KEY_TRACK_PAGES, "99", now)
        .await
        .is_err());
    assert!(db
        .set_setting_validated("pm_poll_interval_sec", "120", now)
        .await
        .is_err());
    assert!(db.set_setting_validated("nope", "1", now).await.is_err());
    db.set_paused(true, now).await.expect("pause");

    let updated = db.runtime_settings().await.expect("updated");
    assert!(updated.paused);
    assert_eq!(
        updated.quiet_hours.expect("quiet hours").format(),
        "23:00-09:00"
    );
}

#[tokio::test]
async fn forums_and_subscriptions_round_trip() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    assert!(db.add_forum(1039, "Free", now).await.expect("add"));
    assert!(!db.add_forum(1039, "Free dev", now).await.expect("re-add"));
    let forums = db.list_forums().await.expect("list");
    assert_eq!(forums.len(), 1);
    assert_eq!(forums[0].title, "Free dev");
    assert_eq!(forums[0].mode().expect("mode"), AlertMode::Off);
    assert!(db
        .set_forum_alert_mode(1039, AlertMode::Above)
        .await
        .expect("alert"));
    assert_eq!(
        db.get_forum(1039)
            .await
            .expect("get")
            .expect("forum")
            .mode()
            .expect("mode"),
        AlertMode::Above
    );
    assert!(db.remove_forum(1039).await.expect("remove"));
    assert!(db.list_forums().await.expect("list").is_empty());

    let events = WatchEvents {
        replies: true,
        bumps: false,
    };
    db.upsert_subscription(500, events, 100, 200, now)
        .await
        .expect("upsert");
    let subscription = db
        .get_subscription(500)
        .await
        .expect("get")
        .expect("subscription");
    assert_eq!(subscription.events(), events);
    assert_eq!(subscription.cursor_post_id, 100);
    assert_eq!(subscription.cursor_bump_ts, 200);

    let due = db.due_subscriptions(now, 180).await.expect("due");
    assert_eq!(due.len(), 1);
    db.update_subscription_cursors(500, 150, 250, now)
        .await
        .expect("cursors");
    assert!(db
        .due_subscriptions(now + 60, 180)
        .await
        .expect("not due")
        .is_empty());
    assert_eq!(
        db.due_subscriptions(now + 181, 180)
            .await
            .expect("due again")
            .len(),
        1
    );
    assert!(db.remove_subscription(500).await.expect("remove"));
    assert!(!db.remove_subscription(500).await.expect("remove again"));
}

#[tokio::test]
async fn bump_threads_lifecycle() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    assert!(db.add_bump_thread(10, now).await.expect("add"));
    assert!(!db.add_bump_thread(10, now).await.expect("re-add"));

    db.update_bump_check(10, Some(now + 500), now, Some("cooldown"))
        .await
        .expect("check");
    let row = db.get_bump_thread(10).await.expect("get").expect("row");
    assert_eq!(row.next_available_at, Some(now + 500));
    assert_eq!(row.last_error.as_deref(), Some("cooldown"));

    db.record_bump_success(10, 1000, Some(2000), now)
        .await
        .expect("success");
    let row = db.get_bump_thread(10).await.expect("get").expect("row");
    assert_eq!(row.last_bump_at, Some(1000));
    assert_eq!(row.next_available_at, Some(2000));
    assert!(row.last_error.is_none());

    let mut tx = db.begin_immediate().await.expect("tx");
    assert!(!Database::mark_external_bump_tx(&mut tx, 10, 1005, now)
        .await
        .expect("too close"));
    assert!(Database::mark_external_bump_tx(&mut tx, 10, 1100, now)
        .await
        .expect("new bump"));
    tx.commit().await.expect("commit");
    let row = db.get_bump_thread(10).await.expect("get").expect("row");
    assert_eq!(row.last_bump_at, Some(1100));
    assert_eq!(row.next_available_at, None);

    assert!(db.remove_bump_thread(10).await.expect("remove"));
}

#[tokio::test]
async fn outbox_deduplicates_and_schedules_retries() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    let payload = EventPayload::NewReplies {
        thread_id: 7,
        title: "T".to_owned(),
        view_url: "u".to_owned(),
        posts: vec![ReplyPreview {
            post_id: 55,
            user_id: 1,
            username: "u".to_owned(),
            post_date: now,
            text: "hi".to_owned(),
        }],
    };
    assert!(db.enqueue_event(&payload, now).await.expect("enqueue"));
    assert!(!db.enqueue_event(&payload, now).await.expect("dedup"));
    assert_eq!(db.pending_outbox_count().await.expect("count"), 1);

    let due = db.due_outbox(now, 10).await.expect("due");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].dedup_key, "replies:7:55");

    db.defer_outbox(due[0].id, now + 100).await.expect("defer");
    assert!(db.due_outbox(now, 10).await.expect("deferred").is_empty());
    assert_eq!(db.due_outbox(now + 100, 10).await.expect("due").len(), 1);

    db.record_outbox_failure(due[0].id, now, now + 5, "boom", 2)
        .await
        .expect("fail 1");
    let still_pending = db.due_outbox(now + 100, 10).await.expect("still");
    assert_eq!(still_pending.len(), 1);
    assert_eq!(still_pending[0].attempts, 1);
    assert!(still_pending[0].failed_at.is_none());

    db.record_outbox_failure(due[0].id, now, now + 5, "boom", 2)
        .await
        .expect("fail 2");
    assert!(db
        .due_outbox(now + 100, 10)
        .await
        .expect("failed")
        .is_empty());
    assert_eq!(db.pending_outbox_count().await.expect("count"), 0);

    let payload2 = EventPayload::OwnBump {
        thread_id: 8,
        title: "T".to_owned(),
        view_url: "u".to_owned(),
        forum_id: 1,
        bump_ts: 1,
        pos: None,
        pos_before: None,
        next_available_at: None,
    };
    db.enqueue_event(&payload2, now).await.expect("enqueue 2");
    let event = db.due_outbox(now, 10).await.expect("due 2");
    db.retry_outbox_later(event[0].id, now + 60)
        .await
        .expect("retry later");
    assert!(db.due_outbox(now, 10).await.expect("later").is_empty());
    let event = db.due_outbox(now + 60, 10).await.expect("due 3");
    assert_eq!(event[0].attempts, 0);
    db.mark_outbox_delivered(event[0].id, now)
        .await
        .expect("delivered");
    assert_eq!(db.pending_outbox_count().await.expect("count"), 0);
}

#[tokio::test]
async fn thread_positions_bump_events_and_analytics() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    let thread = sample_thread(100, 1000);

    let mut tx = db.begin_immediate().await.expect("tx");
    Database::upsert_thread_position_tx(&mut tx, &thread, 5, 4, now)
        .await
        .expect("position");
    let event = BumpEventInput {
        forum_id: 1039,
        thread_id: 100,
        user_id: 42,
        username: "alice".to_owned(),
        bump_ts: 2000,
        detected_at: now,
        interval_sec: Some(18 * 3600),
        pos_before: Some(8),
        pos_after: 1,
        live_pos_after: 1,
        sticky: false,
    };
    assert!(Database::insert_bump_event_tx(&mut tx, &event)
        .await
        .expect("insert"));
    assert!(!Database::insert_bump_event_tx(&mut tx, &event)
        .await
        .expect("duplicate"));
    tx.commit().await.expect("commit");

    let stored = db.get_thread(100).await.expect("get").expect("thread");
    assert_eq!(stored.pos, Some(5));
    assert_eq!(stored.title, "Thread 100");

    let top = db.top_bumpers(1039, 0, 10).await.expect("top");
    assert_eq!(top.len(), 1);
    assert_eq!(top[0].username, "alice");
    assert_eq!(top[0].bump_count, 1);
    assert_eq!(top[0].min_interval_sec, Some(18 * 3600));
    assert_eq!(top[0].best_pos, Some(5));

    let recent = db.recent_bumps(1039, 10).await.expect("recent");
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].title, "Thread 100");
    assert_eq!(recent[0].pos_after, 1);
}

#[tokio::test]
async fn job_state_round_trip() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    assert_eq!(db.get_state_i64(STATE_TG_OFFSET).await.expect("none"), None);
    db.set_state_i64(STATE_TG_OFFSET, 77, now)
        .await
        .expect("set");
    assert_eq!(
        db.get_state_i64(STATE_TG_OFFSET).await.expect("get"),
        Some(77)
    );
    db.set_state_i64(STATE_LAST_POLL_AT, 1234, now)
        .await
        .expect("set");
    assert_eq!(
        db.get_state_i64(STATE_LAST_POLL_AT).await.expect("get"),
        Some(1234)
    );
    db.clear_state(STATE_LAST_POLL_AT).await.expect("clear");
    assert!(db
        .get_state(STATE_LAST_POLL_AT)
        .await
        .expect("get")
        .is_none());
}

#[tokio::test]
async fn clean_schema_has_expected_columns_and_no_legacy_tables() {
    let (_dir, db) = open_db().await;
    let legacy: Option<(String,)> = sqlx::query_as(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'pm_conversations'",
    )
    .fetch_optional(db.pool())
    .await
    .expect("schema query");
    assert!(legacy.is_none());

    let forum_cols: Vec<(i64, String)> = sqlx::query_as("PRAGMA table_info(tracked_forums)")
        .fetch_all(db.pool())
        .await
        .expect("forum columns");
    assert!(forum_cols.iter().any(|(_, name)| name == "alert_new"));

    let bump_cols: Vec<(i64, String)> = sqlx::query_as("PRAGMA table_info(bump_threads)")
        .fetch_all(db.pool())
        .await
        .expect("bump columns");
    assert!(bump_cols.iter().any(|(_, name)| name == "error_attempts"));
}

#[tokio::test]
async fn prune_stale_data_keeps_recent_and_referenced_rows() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    let old = now - 40 * 86_400;
    let very_old = now - 100 * 86_400;

    let mut tx = db.begin_immediate().await.expect("tx");
    Database::upsert_thread_meta_tx(&mut tx, &sample_thread(1, old), old)
        .await
        .expect("old unreferenced thread");
    Database::upsert_thread_meta_tx(&mut tx, &sample_thread(2, old), old)
        .await
        .expect("old subscribed thread");
    Database::upsert_thread_meta_tx(&mut tx, &sample_thread(3, now), now)
        .await
        .expect("fresh thread");
    Database::insert_bump_event_tx(
        &mut tx,
        &BumpEventInput {
            forum_id: 1039,
            thread_id: 3,
            user_id: 1,
            username: "old".to_owned(),
            bump_ts: very_old,
            detected_at: very_old,
            interval_sec: None,
            pos_before: None,
            pos_after: 1,
            live_pos_after: 1,
            sticky: false,
        },
    )
    .await
    .expect("old event");
    Database::insert_bump_event_tx(
        &mut tx,
        &BumpEventInput {
            forum_id: 1039,
            thread_id: 3,
            user_id: 1,
            username: "new".to_owned(),
            bump_ts: now,
            detected_at: now,
            interval_sec: None,
            pos_before: None,
            pos_after: 1,
            live_pos_after: 1,
            sticky: false,
        },
    )
    .await
    .expect("new event");
    tx.commit().await.expect("commit");

    db.upsert_subscription(2, WatchEvents::ALL, 0, 0, old)
        .await
        .expect("sub");

    let payload = EventPayload::ThreadBumped {
        thread_id: 99,
        title: "T".to_owned(),
        view_url: "u".to_owned(),
        forum_id: 1,
        user_id: 1,
        username: "u".to_owned(),
        bump_ts: old,
    };
    db.enqueue_event(&payload, old).await.expect("enqueue");
    let due = db.due_outbox(old, 10).await.expect("due");
    db.mark_outbox_delivered(due[0].id, old)
        .await
        .expect("delivered");

    db.prune_stale_data(now).await.expect("prune");

    assert!(db.get_thread(1).await.expect("thread 1").is_none());
    assert!(db.get_thread(2).await.expect("thread 2").is_some());
    assert!(db.get_thread(3).await.expect("thread 3").is_some());
    let recent = db.recent_bumps(1039, 10).await.expect("recent");
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].username, "new");
    let (outbox_rows,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM outbox")
        .fetch_one(db.pool())
        .await
        .expect("outbox count");
    assert_eq!(outbox_rows, 0);
}

#[tokio::test]
async fn guarded_cursor_update_rejects_stale_subscription_snapshot() {
    let (_dir, db) = open_db().await;
    let now = now_epoch();
    db.upsert_subscription(600, WatchEvents::ALL, 100, 200, now)
        .await
        .expect("subscribe");
    let stale = db
        .get_subscription(600)
        .await
        .expect("get")
        .expect("subscription");
    db.upsert_subscription(600, WatchEvents::ALL, 300, 400, now)
        .await
        .expect("concurrent watch reset");

    let mut tx = db.begin_immediate().await.expect("tx");
    let updated =
        Database::update_subscription_cursors_guarded_tx(&mut tx, &stale, 999, 999, now + 1)
            .await
            .expect("guarded update");
    tx.commit().await.expect("commit");
    assert!(!updated);
    let current = db
        .get_subscription(600)
        .await
        .expect("get")
        .expect("subscription");
    assert_eq!(current.cursor_post_id, 300);
    assert_eq!(current.cursor_bump_ts, 400);

    let mut tx = db.begin_immediate().await.expect("tx");
    let updated =
        Database::update_subscription_cursors_guarded_tx(&mut tx, &current, 999, 999, now + 1)
            .await
            .expect("guarded update");
    tx.commit().await.expect("commit");
    assert!(updated);
    let saved = db
        .get_subscription(600)
        .await
        .expect("get")
        .expect("subscription");
    assert_eq!(saved.cursor_post_id, 999);
    assert_eq!(saved.last_polled_at, Some(now + 1));
}
