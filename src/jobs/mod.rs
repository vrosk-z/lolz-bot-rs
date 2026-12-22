//! Background jobs: listing tracker, subscription poller, bumper, and notifier.

use std::time::Duration;

use tokio_util::sync::CancellationToken;

pub mod bumper;
pub mod notifier;
pub mod pm;
pub mod poller;
pub mod tracker;

/// Sleep that wakes early when cancellation is requested.
pub async fn cancellable_sleep(cancel: &CancellationToken, seconds: u64) -> bool {
    tokio::select! {
        () = tokio::time::sleep(Duration::from_secs(seconds.max(1))) => true,
        () = cancel.cancelled() => false,
    }
}

/// Sleep milliseconds that wakes early when cancellation is requested.
pub async fn cancellable_sleep_ms(cancel: &CancellationToken, millis: u64) -> bool {
    tokio::select! {
        () = tokio::time::sleep(Duration::from_millis(millis)) => true,
        () = cancel.cancelled() => false,
    }
}
