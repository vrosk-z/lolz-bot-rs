//! Outbox notifier: renders queued events and delivers them to the owner.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::context::AppContext;
use crate::domain::event::EventPayload;
use crate::presentation::time::minute_of_day;
use crate::presentation::views::render_event;
use crate::storage::now_epoch;
use crate::storage::state::{STATE_LAST_NOTIFY_ERROR, STATE_NOTIFIER_BACKOFF_UNTIL};
use crate::telegram::TelegramError;

const BATCH_LIMIT: i64 = 10;
const MAX_ATTEMPTS: i64 = 8;
const QUIET_BATCH_LIMIT: i64 = 100;

/// Run the notifier loop until cancelled.
pub async fn run_notifier(ctx: Arc<AppContext>, cancel: CancellationToken) {
    loop {
        if let Err(error) = notify_once(&ctx).await {
            tracing::warn!(%error, "notifier cycle failed");
        }
        if !super::cancellable_sleep(&cancel, 2).await {
            return;
        }
    }
}

/// Deliver all due outbox events once.
pub async fn notify_once(ctx: &AppContext) -> Result<(), crate::storage::StorageError> {
    let now = now_epoch();
    if let Some(until) = ctx.db.get_state_i64(STATE_NOTIFIER_BACKOFF_UNTIL).await? {
        if now < until {
            return Ok(());
        }
    }
    let settings = ctx.db.runtime_settings().await?;
    if settings.paused {
        return Ok(());
    }

    if let Some(quiet) = settings.quiet_hours {
        let minute = minute_of_day(now, settings.utc_offset_min);
        if quiet.contains(minute) {
            let resume_at = now.saturating_add(quiet.seconds_until_end(minute));
            let events = ctx.db.due_outbox(now, QUIET_BATCH_LIMIT).await?;
            for event in events {
                ctx.db.defer_outbox(event.id, resume_at).await?;
            }
            return Ok(());
        }
    }

    let events = ctx.db.due_outbox(now, BATCH_LIMIT).await?;
    for event in events {
        let payload: EventPayload = match serde_json::from_str(&event.payload) {
            Ok(payload) => payload,
            Err(_) => {
                tracing::error!(outbox_id = event.id, "outbox payload is malformed");
                ctx.db
                    .record_outbox_failure(event.id, now, now, "invalid payload", 1)
                    .await?;
                ctx.db
                    .set_state(STATE_LAST_NOTIFY_ERROR, "invalid outbox payload", now)
                    .await?;
                continue;
            }
        };
        let view = render_event(&payload, settings.lang, settings.utc_offset_min);
        match ctx
            .tg
            .send_message(ctx.admin_id, &view.text, view.keyboard)
            .await
        {
            Ok(_) => {
                ctx.db.mark_outbox_delivered(event.id, now).await?;
                if ctx.db.failed_outbox_count().await? == 0 {
                    ctx.db.clear_state(STATE_LAST_NOTIFY_ERROR).await?;
                }
            }
            Err(error) => {
                handle_delivery_error(ctx, event.id, event.attempts, error, now).await?;
                break;
            }
        }
    }
    Ok(())
}

async fn handle_delivery_error(
    ctx: &AppContext,
    outbox_id: i64,
    attempts: i64,
    error: TelegramError,
    now: i64,
) -> Result<(), crate::storage::StorageError> {
    let message = error.to_string();
    ctx.db
        .set_state(STATE_LAST_NOTIFY_ERROR, &message, now)
        .await?;
    let until = if error.is_unauthorized() {
        tracing::error!(
            outbox_id,
            "telegram rejected the bot token; delaying delivery"
        );
        ctx.db
            .retry_outbox_later(outbox_id, now.saturating_add(60))
            .await?;
        now.saturating_add(60)
    } else if let Some(retry_after) = error.retry_after() {
        let delay = i64::from(retry_after.max(1));
        tracing::warn!(
            outbox_id,
            delay,
            "telegram rate limited notification delivery"
        );
        ctx.db
            .retry_outbox_later(outbox_id, now.saturating_add(delay))
            .await?;
        now.saturating_add(delay)
    } else {
        let exponent = u32::try_from(attempts).unwrap_or(0).min(7);
        let delay = 5_i64.saturating_mul(1_i64 << exponent).min(600);
        tracing::warn!(outbox_id, %error, delay, "notification delivery failed");
        ctx.db
            .record_outbox_failure(
                outbox_id,
                now,
                now.saturating_add(delay),
                &error.to_string(),
                MAX_ATTEMPTS,
            )
            .await?;
        now.saturating_add(delay)
    };
    ctx.db
        .set_state(STATE_NOTIFIER_BACKOFF_UNTIL, &until.to_string(), now)
        .await?;
    Ok(())
}
