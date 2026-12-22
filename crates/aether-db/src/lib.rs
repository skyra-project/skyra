//! Aether's side of the PostgreSQL database, which has the TypeScript bot's
//! schema until that bot is retired.

mod cases;
mod ids;
mod schedule;
pub mod settings;
mod users;

pub use cases::{Case, CaseError, CaseFlags, CaseKind, Completes, CreatedCase, NewCase};
pub use schedule::{ModerationTask, ScheduleRow};
pub use settings::{GuildSettings, SettingsStore};
pub use sqlx::{Error, PgPool, Result};
use sqlx::{
	migrate::{MigrateError, Migrator},
	postgres::PgPoolOptions,
};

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

	pub async fn migrate(&self) -> Result<(), MigrateError> {
		MIGRATOR.run(&self.pool).await
	}
}
