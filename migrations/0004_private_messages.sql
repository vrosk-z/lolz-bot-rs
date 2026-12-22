-- Cursors and cached metadata for forum private conversations.
CREATE TABLE pm_conversations (
    conversation_id INTEGER PRIMARY KEY CHECK (conversation_id > 0),
    title TEXT NOT NULL DEFAULT '',
    is_group INTEGER NOT NULL DEFAULT 0 CHECK (is_group IN (0, 1)),
    last_message_id INTEGER NOT NULL DEFAULT 0,
    last_update_date INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);
