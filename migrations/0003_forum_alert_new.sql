-- Allow alerting on newly created threads per tracked forum.
ALTER TABLE tracked_forums ADD COLUMN alert_new INTEGER NOT NULL DEFAULT 0 CHECK (alert_new IN (0, 1));
