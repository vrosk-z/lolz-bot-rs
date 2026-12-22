-- Drop storage for the removed private-message feature.
-- Migration 0004 stays in place so databases that already applied it still upgrade.

DROP TABLE IF EXISTS pm_conversations;

DELETE FROM settings
WHERE key IN ('pm_poll_interval_sec', 'pm_alerts');

DELETE FROM job_state
WHERE name IN ('last_pm_at', 'last_pm_error', 'pm_baselined');
