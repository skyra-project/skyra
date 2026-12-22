use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Row, postgres::PgRow, types::Json};
use time::{Duration, OffsetDateTime, PrimitiveDateTime};
use twilight_model::id::{
	Id,
	marker::{GuildMarker, UserMarker},
};

use crate::{Database, Result, cases, ids};

/// How long an action may take before it counts as interrupted.
const PATIENCE: Duration = Duration::MINUTE;

/// An action on a user that has no case yet. Saving the case removes it.
#[derive(Clone, Debug, PartialEq)]
pub struct UnfinishedAction {
	pub guild_id: Id<GuildMarker>,
	pub user_id: Id<UserMarker>,
	pub created_at: OffsetDateTime,
	pub data: UnfinishedCase,
}

/// What the case will say.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct UnfinishedCase {
	pub moderator_id: Id<UserMarker>,
	pub kind: i16,
	pub undo: bool,
	/// The case whose time was over.
	#[serde(default)]
	pub ends: Option<i32>,
	/// In milliseconds.
	pub duration: Option<i64>,
	pub reason: Option<String>,
	pub extra_data: Option<Value>,
}

impl Database {
	/// Remembers an action before it happens. A user has at most one, so this
	/// replaces an earlier one that nobody could look into.
	pub async fn begin_action(&self, action: &UnfinishedAction) -> Result<()> {
		sqlx::query(
			r#"INSERT INTO "unfinished_action" ("guild_id", "user_id", "created_at", "check_at", "data")
			VALUES ($1, $2, $3, $4, $5)
			ON CONFLICT ("guild_id", "user_id") DO UPDATE
			SET "created_at" = EXCLUDED."created_at", "check_at" = EXCLUDED."check_at", "data" = EXCLUDED."data""#,
		)
		.bind(ids::text(action.guild_id))
		.bind(ids::text(action.user_id))
		.bind(cases::utc(action.created_at))
		.bind(cases::utc(action.created_at + PATIENCE))
		.bind(Json(&action.data))
		.execute(&self.pool)
		.await
		.map(drop)
	}

	pub async fn unfinished_action(
		&self,
		guild: Id<GuildMarker>,
		user: Id<UserMarker>,
	) -> Result<Option<UnfinishedAction>> {
		let row = sqlx::query(r#"SELECT * FROM "unfinished_action" WHERE "guild_id" = $1 AND "user_id" = $2"#)
			.bind(ids::text(guild))
			.bind(ids::text(user))
			.fetch_optional(&self.pool)
			.await?;
		Ok(row.as_ref().and_then(readable))
	}

	/// The actions to look into at `now`, oldest first. Those that cannot be read
	/// wait for a version that can.
	pub async fn interrupted_actions(&self, now: OffsetDateTime, limit: i64) -> Result<Vec<UnfinishedAction>> {
		let rows =
			sqlx::query(r#"SELECT * FROM "unfinished_action" WHERE "check_at" <= $1 ORDER BY "check_at" LIMIT $2"#)
				.bind(cases::utc(now))
				.bind(limit)
				.fetch_all(&self.pool)
				.await?;
		let mut actions = Vec::with_capacity(rows.len());
		for row in &rows {
			match readable(row) {
				Some(action) => actions.push(action),
				None => {
					sqlx::query(
						r#"UPDATE "unfinished_action" SET "check_at" = $3 WHERE "guild_id" = $1 AND "user_id" = $2"#,
					)
					.bind(row.try_get::<&str, _>("guild_id")?)
					.bind(row.try_get::<&str, _>("user_id")?)
					.bind(cases::utc(now + Duration::DAY))
					.execute(&self.pool)
					.await?;
				}
			}
		}
		Ok(actions)
	}

	pub async fn postpone_action(
		&self,
		guild: Id<GuildMarker>,
		user: Id<UserMarker>,
		time: OffsetDateTime,
	) -> Result<()> {
		sqlx::query(r#"UPDATE "unfinished_action" SET "check_at" = $3 WHERE "guild_id" = $1 AND "user_id" = $2"#)
			.bind(ids::text(guild))
			.bind(ids::text(user))
			.bind(cases::utc(time))
			.execute(&self.pool)
			.await
			.map(drop)
	}

	/// Drops an action that did not happen.
	pub async fn forget_action(&self, guild: Id<GuildMarker>, user: Id<UserMarker>) -> Result<()> {
		sqlx::query(r#"DELETE FROM "unfinished_action" WHERE "guild_id" = $1 AND "user_id" = $2"#)
			.bind(ids::text(guild))
			.bind(ids::text(user))
			.execute(&self.pool)
			.await
			.map(drop)
	}
}

fn readable(row: &PgRow) -> Option<UnfinishedAction> {
	read(row).inspect_err(|error| tracing::error!(%error, "skipped an unfinished action that cannot be read")).ok()
}

fn read(row: &PgRow) -> Result<UnfinishedAction> {
	Ok(UnfinishedAction {
		guild_id: ids::required("guild_id", row.try_get("guild_id")?)?,
		user_id: ids::required("user_id", row.try_get("user_id")?)?,
		created_at: row.try_get::<PrimitiveDateTime, _>("created_at")?.assume_utc(),
		data: row.try_get::<Json<UnfinishedCase>, _>("data")?.0,
	})
}
