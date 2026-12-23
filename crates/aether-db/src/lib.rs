//! Aether's side of the PostgreSQL database, which has the TypeScript bot's
//! schema until that bot is retired.

mod application;
mod cases;
mod ids;
mod lockdowns;
mod removals;
mod schedule;
pub mod settings;
mod twitch;
mod unfinished;
mod users;

pub use application::Owner;
pub use cases::{Case, CaseError, CaseFilter, CaseFlags, CaseKind, Completes, CreatedCase, MAXIMUM_TIMEOUT, NewCase};
pub use lockdowns::{Deleted, Lockdown, Locked, SavedLockdown};
pub use schedule::{ModerationTask, ScheduleRow};
pub use settings::{GuildSettings, SettingsStore};
pub use sqlx::{Error, PgPool, Result};
use sqlx::{
	migrate::{MigrateError, Migrator},
	postgres::PgPoolOptions,
};
pub use twitch::{StreamEvent, StreamNotification, StreamSubscription};
pub use unfinished::{UnfinishedAction, UnfinishedCase};

static MIGRATOR: Migrator = sqlx::migrate!();

/// Every query. Cheap to clone.
#[derive(Clone, Debug)]
pub struct Database {
	pool: PgPool,
}

impl Database {
	pub async fn connect(url: &str) -> Result<Self> {
		Ok(Self::new(PgPoolOptions::new().max_connections(10).connect(url).await?))
	}

	pub fn new(pool: PgPool) -> Self {
		Self { pool }
	}

	/// Changes the tables to what this version needs.
	pub async fn migrate(&self) -> Result<(), MigrateError> {
		MIGRATOR.run(&self.pool).await
	}

	/// Whether [`migrate`](Self::migrate) has nothing to do. A database that it
	/// never ran on belongs to another bot.
	pub async fn is_migrated(&self) -> Result<bool> {
		if sqlx::query_scalar::<_, bool>("SELECT to_regclass('_sqlx_migrations') IS NULL").fetch_one(&self.pool).await?
		{
			return Ok(false);
		}
		let applied = sqlx::query_scalar::<_, i64>("SELECT version FROM _sqlx_migrations WHERE success")
			.fetch_all(&self.pool)
			.await?;
		Ok(MIGRATOR.iter().all(|migration| applied.contains(&migration.version)))
	}
}
