//! Application composition, background task supervision, and CLI entrypoints.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::bot::router::run_bot;
use crate::config::{Config, ConfigError};
use crate::context::AppContext;
use crate::jobs::bumper::run_bumper;
use crate::jobs::notifier::run_notifier;
use crate::jobs::poller::run_poller;
use crate::jobs::tracker::run_tracker;
use crate::lolz::{LolzClient, LolzError};
use crate::storage::{Database, StorageError};
use crate::telegram::{TelegramClient, TelegramError};

/// Top-level application error.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// Configuration failure.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// Storage failure.
    #[error(transparent)]
    Storage(#[from] StorageError),
    /// Lolzteam API failure.
    #[error(transparent)]
    Lolz(#[from] LolzError),
    /// Telegram failure.
    #[error(transparent)]
    Telegram(#[from] TelegramError),
}

async fn build_context(config: &Config) -> Result<Arc<AppContext>, AppError> {
    let db = Database::connect(&config.db_path).await?;
    let lolz = Arc::new(LolzClient::new(
        config.lolz_api_token.clone(),
        &config.lolz_api_base_url,
    )?);
    let tg = Arc::new(TelegramClient::new(
        config.tg_bot_token.clone(),
        &config.tg_api_base_url,
    )?);
    Ok(Arc::new(AppContext {
        db,
        lolz,
        tg,
        admin_id: config.admin_id,
    }))
}

/// Validate credentials and API reachability without sending messages.
pub async fn check(config: Config) -> Result<(), AppError> {
    let ctx = build_context(&config).await?;
    let me = ctx.tg.get_me().await?;
    tracing::info!(bot = %me.username.unwrap_or_default(), "telegram token ok");
    ctx.lolz.check().await?;
    tracing::info!("lolz token ok");
    ctx.db.close().await;
    Ok(())
}

async fn wait_for_shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = terminate.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// Run the long-lived bot and all background jobs until shutdown.
pub async fn run(config: Config) -> Result<(), AppError> {
    let ctx = build_context(&config).await?;
    let cancel = CancellationToken::new();

    let signal_cancel = cancel.clone();
    let signal_task = tokio::spawn(async move {
        wait_for_shutdown().await;
        tracing::info!("shutdown requested");
        signal_cancel.cancel();
    });

    let tracker = tokio::spawn(run_tracker(Arc::clone(&ctx), cancel.child_token()));
    let poller = tokio::spawn(run_poller(Arc::clone(&ctx), cancel.child_token()));
    let bumper = tokio::spawn(run_bumper(Arc::clone(&ctx), cancel.child_token()));
    let notifier = tokio::spawn(run_notifier(Arc::clone(&ctx), cancel.child_token()));

    let bot_result = run_bot(Arc::clone(&ctx), cancel.child_token()).await;
    cancel.cancel();
    let _ = tokio::join!(tracker, poller, bumper, notifier, signal_task);
    ctx.db.close().await;
    bot_result.map_err(AppError::from)
}
