-- Track consecutive bump error attempts for exponential backoff.
ALTER TABLE bump_threads ADD COLUMN error_attempts INTEGER NOT NULL DEFAULT 0;
