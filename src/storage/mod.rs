//! SQLite storage: connection management, migrations, and repositories.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};
use sqlx::{Sqlite, Transaction};

pub mod analytics;
pub mod bump_threads;
pub mod forums;
pub mod outbox;
pub mod pm;
pub mod settings;
pub mod state;
pub mod subscriptions;
pub mod threads;

/// Storage-layer failure. Messages never include bound values.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    /// SQLx operation failure.
    #[error("database error: {0}")]
    Sqlx(#[from] sqlx::Error),
    /// Migration execution failure.
    #[error("migration error: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    /// Stored data violates an expected invariant.
    #[error("invalid stored data: {0}")]
    InvalidData(&'static str),
}

/// Storage result alias.
pub type StorageResult<T> = Result<T, StorageError>;

/// Shared SQLite database with a single serialized connection.
#[derive(Clone)]
pub struct Database {
    pool: SqlitePool,
}

impl Database {
    /// Open a database, configure durability pragmas, and run migrations.
    pub async fn connect(db_path: &Path) -> StorageResult<Self> {
        if let Some(parent) = db_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let options = SqliteConnectOptions::new()
            .filename(db_path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Full)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(10));
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            .acquire_timeout(Duration::from_secs(30))
            .connect_with(options)
            .await?;
        sqlx::migrate!("./migrations").run(&pool).await?;
        Ok(Self { pool })
    }

    /// Borrow the underlying pool.
    #[must_use]
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Start a write transaction with `BEGIN IMMEDIATE`.
    pub async fn begin_immediate(&self) -> StorageResult<Transaction<'_, Sqlite>> {
        Ok(self.pool.begin_with("BEGIN IMMEDIATE").await?)
    }

    /// Close all connections.
    pub async fn close(&self) {
        self.pool.close().await;
    }
}

impl From<std::io::Error> for StorageError {
    fn from(error: std::io::Error) -> Self {
        Self::Sqlx(sqlx::Error::Io(error))
    }
}

/// Current UTC epoch seconds.
#[must_use]
pub fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_secs()).ok())
        .unwrap_or(0)
}
