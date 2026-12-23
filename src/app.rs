//! Application composition, background task supervision, and CLI entrypoints.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio::task::{JoinError, JoinSet};
use tokio_util::sync::CancellationToken;

use crate::bot::router::run_bot;
use crate::config::{Config, ConfigError};
use crate::context::{AppContext, ThreadLocks};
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
    /// A background job stopped or panicked before shutdown was requested.
    #[error("background job failed: {0}")]
    Job(String),
}

fn job_failure(result: Result<&'static str, JoinError>) -> AppError {
    match result {
        Ok(name) => AppError::Job(format!("{name} stopped unexpectedly")),
        Err(error) => AppError::Job(format!("{error}")),
    }
}

async fn supervise<F>(
    bot: F,
    cancel: &CancellationToken,
    jobs: JoinSet<&'static str>,
) -> Result<(), AppError>
where
    F: Future<Output = Result<(), AppError>>,
{
    supervise_with_timeout(bot, cancel, jobs, Duration::from_secs(8)).await
}

async fn supervise_with_timeout<F>(
    bot: F,
    cancel: &CancellationToken,
    mut jobs: JoinSet<&'static str>,
    shutdown_timeout: Duration,
) -> Result<(), AppError>
where
    F: Future<Output = Result<(), AppError>>,
{
    enum Wake {
        Bot(Result<(), AppError>),
        Job(Result<&'static str, JoinError>),
    }

    tokio::pin!(bot);
    let mut shutdown_error = None;
    let mut bot_result = None;
    let wake = tokio::select! {
        result = &mut bot => Wake::Bot(result),
        Some(joined) = jobs.join_next() => Wake::Job(joined),
    };
    match wake {
        Wake::Bot(result) => bot_result = Some(result),
        Wake::Job(joined) => {
            if cancel.is_cancelled() {
                if let Err(error) = joined {
                    if !error.is_cancelled() {
                        shutdown_error = Some(AppError::Job(error.to_string()));
                    }
                }
            } else {
                cancel.cancel();
                jobs.abort_all();
                while jobs.join_next().await.is_some() {}
                let error = job_failure(joined);
                tracing::error!(%error, "background job stopped unexpectedly");
                return Err(error);
            }
        }
    }

    cancel.cancel();
    let started = tokio::time::Instant::now();
    let bot_result = match bot_result {
        Some(result) => result,
        None => {
            let remaining = shutdown_timeout.saturating_sub(started.elapsed());
            match tokio::time::timeout(remaining, &mut bot).await {
                Ok(result) => result,
                Err(_) => {
                    tracing::warn!("bot handler did not stop within shutdown timeout");
                    Ok(())
                }
            }
        }
    };

    let remaining = shutdown_timeout.saturating_sub(started.elapsed());
    let drain = async {
        while let Some(joined) = jobs.join_next().await {
            if let Err(error) = joined {
                if !error.is_cancelled() {
                    tracing::error!(%error, "background job failed during shutdown");
                    shutdown_error.get_or_insert(AppError::Job(error.to_string()));
                }
            }
        }
    };
    if tokio::time::timeout(remaining, drain).await.is_err() {
        tracing::warn!("background jobs did not stop within shutdown timeout; aborting");
        jobs.abort_all();
        while let Some(joined) = jobs.join_next().await {
            if let Err(error) = joined {
                if !error.is_cancelled() {
                    tracing::error!(%error, "background job failed during shutdown");
                }
            }
        }
    }

    match (bot_result, shutdown_error) {
        (Ok(()), Some(error)) => Err(error),
        (Ok(()), None) => Ok(()),
        (Err(error), _) => Err(error),
    }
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
        bump_locks: Arc::new(ThreadLocks::default()),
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

    let mut jobs: JoinSet<&'static str> = JoinSet::new();
    {
        let ctx = Arc::clone(&ctx);
        let token = cancel.child_token();
        jobs.spawn(async move {
            run_tracker(ctx, token).await;
            "tracker"
        });
    }
    {
        let ctx = Arc::clone(&ctx);
        let token = cancel.child_token();
        jobs.spawn(async move {
            run_poller(ctx, token).await;
            "poller"
        });
    }
    {
        let ctx = Arc::clone(&ctx);
        let token = cancel.child_token();
        jobs.spawn(async move {
            run_bumper(ctx, token).await;
            "bumper"
        });
    }
    {
        let ctx = Arc::clone(&ctx);
        let token = cancel.child_token();
        jobs.spawn(async move {
            run_notifier(ctx, token).await;
            "notifier"
        });
    }
    let result = supervise(
        run_bot(Arc::clone(&ctx), cancel.child_token()),
        &cancel,
        jobs,
    )
    .await;
    signal_task.abort();
    let _ = signal_task.await;
    ctx.db.close().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn supervise_fails_when_a_job_exits_early() {
        let cancel = CancellationToken::new();
        let mut jobs = JoinSet::new();
        jobs.spawn(async { "tracker" });
        let bot = std::future::pending::<Result<(), AppError>>();
        let result = supervise(bot, &cancel, jobs).await;
        assert!(matches!(result, Err(AppError::Job(_))));
        assert!(cancel.is_cancelled());
    }

    #[tokio::test]
    async fn supervise_accepts_job_exits_after_cancellation() {
        let cancel = CancellationToken::new();
        let mut jobs = JoinSet::new();
        let job_cancel = cancel.clone();
        jobs.spawn(async move {
            job_cancel.cancelled().await;
            "notifier"
        });
        let bot_cancel = cancel.clone();
        cancel.cancel();
        let result = supervise(
            async move {
                bot_cancel.cancelled().await;
                Ok(())
            },
            &cancel,
            jobs,
        )
        .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    #[allow(clippy::panic)]
    async fn supervise_fails_when_a_job_panics() {
        let cancel = CancellationToken::new();
        let mut jobs = JoinSet::new();
        jobs.spawn(async {
            panic!("boom");
        });
        let bot = std::future::pending::<Result<(), AppError>>();
        let result = supervise(bot, &cancel, jobs).await;
        match result {
            Err(AppError::Job(message)) => assert!(message.contains("panicked")),
            other => panic!("unexpected result: {other:?}"),
        }
    }
    #[tokio::test]
    async fn supervise_times_out_waiting_for_bot_after_job_cancelled() {
        let cancel = CancellationToken::new();
        let mut jobs = JoinSet::new();
        let job_cancel = cancel.clone();
        jobs.spawn(async move {
            job_cancel.cancelled().await;
            "tracker"
        });
        let signal = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            signal.cancel();
        });
        let bot = std::future::pending::<Result<(), AppError>>();
        let outcome = tokio::time::timeout(
            Duration::from_secs(2),
            supervise_with_timeout(bot, &cancel, jobs, Duration::from_millis(50)),
        )
        .await;
        assert!(outcome.is_ok(), "supervisor hung past shutdown timeout");
        if let Ok(result) = outcome {
            assert!(result.is_ok());
        }
    }

    #[tokio::test]
    async fn supervise_aborts_jobs_that_ignore_shutdown_without_failing() {
        let cancel = CancellationToken::new();
        let mut jobs = JoinSet::new();
        jobs.spawn(std::future::pending::<&'static str>());
        let result =
            supervise_with_timeout(async { Ok(()) }, &cancel, jobs, Duration::from_millis(50))
                .await;
        assert!(result.is_ok());
    }
}
