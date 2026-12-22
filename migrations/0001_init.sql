-- Initial schema for lolz-bot-rs.
-- All timestamps are UTC epoch seconds.

CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE job_state (
    name TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE tracked_forums (
    forum_id INTEGER PRIMARY KEY CHECK (forum_id > 0),
    title TEXT NOT NULL DEFAULT '',
    alert_mode TEXT NOT NULL DEFAULT 'off' CHECK (alert_mode IN ('off', 'above', 'all')),
    alert_new INTEGER NOT NULL DEFAULT 0 CHECK (alert_new IN (0, 1)),
    added_at INTEGER NOT NULL
);

CREATE TABLE bump_threads (
    thread_id INTEGER PRIMARY KEY CHECK (thread_id > 0),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    added_at INTEGER NOT NULL,
    last_bump_at INTEGER,
    next_available_at INTEGER,
    last_checked_at INTEGER,
    last_error TEXT,
    error_attempts INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE subscriptions (
    thread_id INTEGER PRIMARY KEY CHECK (thread_id > 0),
    watch_replies INTEGER NOT NULL DEFAULT 1 CHECK (watch_replies IN (0, 1)),
    watch_bumps INTEGER NOT NULL DEFAULT 1 CHECK (watch_bumps IN (0, 1)),
    cursor_post_id INTEGER NOT NULL DEFAULT 0,
    cursor_bump_ts INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    last_polled_at INTEGER
);

CREATE TABLE threads (
    thread_id INTEGER PRIMARY KEY CHECK (thread_id > 0),
    forum_id INTEGER NOT NULL DEFAULT 0,
    author_id INTEGER NOT NULL DEFAULT 0,
    author_name TEXT NOT NULL DEFAULT '',
    title TEXT NOT NULL DEFAULT '',
    view_url TEXT NOT NULL DEFAULT '',
    sticky INTEGER NOT NULL DEFAULT 0 CHECK (sticky IN (0, 1)),
    last_bump_date INTEGER NOT NULL DEFAULT 0,
    last_post_id INTEGER NOT NULL DEFAULT 0,
    last_post_date INTEGER NOT NULL DEFAULT 0,
    reply_count INTEGER NOT NULL DEFAULT 0,
    view_count INTEGER NOT NULL DEFAULT 0,
    pos INTEGER,
    live_pos INTEGER,
    first_seen_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX idx_threads_forum_pos ON threads(forum_id, pos);

CREATE TABLE bump_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    forum_id INTEGER NOT NULL,
    thread_id INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    username TEXT NOT NULL,
    bump_ts INTEGER NOT NULL,
    detected_at INTEGER NOT NULL,
    interval_sec INTEGER,
    pos_before INTEGER,
    pos_after INTEGER NOT NULL,
    live_pos_after INTEGER NOT NULL,
    sticky INTEGER NOT NULL DEFAULT 0 CHECK (sticky IN (0, 1)),
    UNIQUE (thread_id, bump_ts)
);

CREATE INDEX idx_bump_events_forum_ts ON bump_events(forum_id, bump_ts DESC);
CREATE INDEX idx_bump_events_user ON bump_events(forum_id, user_id, bump_ts DESC);

CREATE TABLE outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    dedup_key TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL,
    payload TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    due_at INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt_at INTEGER NOT NULL,
    delivered_at INTEGER,
    failed_at INTEGER,
    last_error TEXT
);

CREATE INDEX idx_outbox_pending ON outbox(delivered_at, failed_at, next_attempt_at);
