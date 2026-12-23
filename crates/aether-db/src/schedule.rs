use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, types::Json};
use time::{OffsetDateTime, PrimitiveDateTime};
use twilight_model::id::{
	Id,
	marker::{GuildMarker, UserMarker},
};

use crate::{Database, Result, cases};

/// A row of `schedule`. Until the TypeScript bot is retired, either bot must be
/// able to run what the other wrote.
#[derive(Clone, Debug, FromRow)]
pub struct ScheduleRow {
	pub id: i32,
	pub task_id: String,
	/// UTC.
	pub time: PrimitiveDateTime,
	/// A cron pattern.
	pub recurring: Option<String>,
	pub data: Json<Value>,
}

/// The `data` of every `moderationEnd…` row, other than of lockdowns.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ModerationTask {
	#[serde(rename = "caseID")]
	pub case_id: i32,
	#[serde(rename = "userID")]
	pub user_id: Id<UserMarker>,
	#[serde(rename = "guildID")]
	pub guild_id: Id<GuildMarker>,
	/// Rows from before 2024 lack it.
	#[serde(rename = "type")]
	pub kind: Option<i16>,
	pub duration: i64,
	#[serde(rename = "extraData")]
	pub extra_data: Option<Value>,
	#[serde(default, rename = "scheduleRetryCount", skip_serializing_if = "Option::is_none")]
	pub retry_count: Option<u32>,
}

impl Database {
	/// The moderation actions to end at `now`, oldest first. Lockdowns have no
	/// case, see [`Self::due_lockdowns`]. Other rows are of the TypeScript bot.
	pub async fn due_moderation_tasks(&self, now: OffsetDateTime, limit: i64) -> Result<Vec<ScheduleRow>> {
		sqlx::query_as(
			r#"SELECT "id", "task_id", "time", "recurring", "data" FROM "schedule"
			WHERE "time" <= $1 AND "task_id" LIKE 'moderationEnd%' AND "task_id" <> 'moderationEndLockdown'
			ORDER BY "time", "id" LIMIT $2"#,
		)
		.bind(cases::utc(now))
		.bind(limit)
		.fetch_all(&self.pool)
		.await
	}

	pub async fn postpone_task(&self, id: i32, time: OffsetDateTime) -> Result<()> {
		sqlx::query(r#"UPDATE "schedule" SET "time" = $2 WHERE "id" = $1"#)
			.bind(id)
			.bind(cases::utc(time))
			.execute(&self.pool)
			.await
			.map(drop)
	}

	/// Makes the end of a case due now.
	pub async fn hasten_task(&self, guild: Id<GuildMarker>, case: i32) -> Result<()> {
		sqlx::query(
			r#"UPDATE "schedule" SET "time" = $3 WHERE "task_id" LIKE 'moderationEnd%' AND "time" > $3
				AND "data"->>'guildID' = $1 AND ("data"->>'caseID')::int = $2"#,
		)
		.bind(guild.to_string())
		.bind(case)
		.bind(cases::utc(OffsetDateTime::now_utc()))
		.execute(&self.pool)
		.await
		.map(drop)
	}

	pub async fn delete_task(&self, id: i32) -> Result<()> {
		sqlx::query(r#"DELETE FROM "schedule" WHERE "id" = $1"#).bind(id).execute(&self.pool).await.map(drop)
	}
}
