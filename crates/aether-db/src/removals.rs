use time::{OffsetDateTime, PrimitiveDateTime};
use twilight_model::id::{Id, marker::GuildMarker};

use crate::{Database, Result, cases, ids};

/// The row of the daily task in `schedule`, which the TypeScript bot has too.
const TASK: &str = "guildCleanup";

impl Database {
	/// Remembers that Skyra is no longer in a guild. With `is_new`, its time
	/// starts over.
	pub async fn record_removals(&self, guilds: &[Id<GuildMarker>], at: OffsetDateTime, is_new: bool) -> Result<()> {
		sqlx::query(
			r#"INSERT INTO "guild_removals" ("guild_id", "removed_at") SELECT UNNEST($1::varchar[]), $2
			ON CONFLICT ("guild_id") DO UPDATE SET "removed_at" = EXCLUDED."removed_at" WHERE $3"#,
		)
		.bind(texts(guilds))
		.bind(cases::utc(at))
		.bind(is_new)
		.execute(&self.pool)
		.await
		.map(drop)
	}

	/// Skyra is in these guilds, so their data stays.
	pub async fn forget_removals(&self, guilds: &[Id<GuildMarker>]) -> Result<()> {
		sqlx::query(r#"DELETE FROM "guild_removals" WHERE "guild_id" = ANY($1)"#)
			.bind(texts(guilds))
			.execute(&self.pool)
			.await
			.map(drop)
	}

	/// The guilds without Skyra and since when, oldest first.
	pub async fn removals(&self) -> Result<Vec<(Id<GuildMarker>, OffsetDateTime)>> {
		let rows = sqlx::query_as::<_, (String, PrimitiveDateTime)>(
			r#"SELECT "guild_id", "removed_at" FROM "guild_removals" ORDER BY "removed_at""#,
		)
		.fetch_all(&self.pool)
		.await?;
		Ok(rows.iter().filter_map(|(id, at)| Some((id.parse().ok()?, at.assume_utc()))).collect())
	}

	/// Every guild that anything is saved about.
	pub async fn stored_guilds(&self) -> Result<Vec<Id<GuildMarker>>> {
		let ids = sqlx::query_scalar::<_, String>(
			r#"SELECT "id" FROM "guilds"
			UNION SELECT "guild_id" FROM "moderation"
			UNION SELECT "guild_id" FROM "deleted_case"
			UNION SELECT "guild_id" FROM "guild_subscription"
			UNION SELECT "guild_id" FROM "unfinished_action"
			UNION SELECT COALESCE("data"->>'guildID', "data"->>'guildId') FROM "schedule"
				WHERE COALESCE("data"->>'guildID', "data"->>'guildId') IS NOT NULL"#,
		)
		.fetch_all(&self.pool)
		.await?;
		Ok(ids.iter().filter_map(|id| id.parse().ok()).collect())
	}

	/// Deletes everything about a guild that was removed before then, all or
	/// nothing. `is_gone` is asked right before it becomes final. Returns whether
	/// it was deleted.
	pub async fn delete_guild(
		&self,
		guild: Id<GuildMarker>,
		removed_before: OffsetDateTime,
		is_gone: impl Fn() -> bool,
	) -> Result<bool> {
		let mut transaction = self.pool.begin().await?;
		// It is gone when Skyra was invited back.
		let removal = sqlx::query(r#"DELETE FROM "guild_removals" WHERE "guild_id" = $1 AND "removed_at" < $2"#)
			.bind(ids::text(guild))
			.bind(cases::utc(removed_before))
			.execute(&mut *transaction)
			.await?;
		if removal.rows_affected() == 0 {
			return Ok(false);
		}
		for query in [
			r#"DELETE FROM "guilds" WHERE "id" = $1"#,
			r#"DELETE FROM "moderation" WHERE "guild_id" = $1"#,
			r#"DELETE FROM "deleted_case" WHERE "guild_id" = $1"#,
			r#"DELETE FROM "guild_subscription" WHERE "guild_id" = $1"#,
			r#"DELETE FROM "unfinished_action" WHERE "guild_id" = $1"#,
			// Lockdowns write it differently.
			r#"DELETE FROM "schedule" WHERE "data"->>'guildID' = $1 OR "data"->>'guildId' = $1"#,
		] {
			sqlx::query(query).bind(ids::text(guild)).execute(&mut *transaction).await?;
		}
		if !is_gone() {
			return Ok(false);
		}
		transaction.commit().await?;
		Ok(true)
	}

	/// When to look for guilds to delete next. The first time, it is `first`.
	pub async fn next_cleanup(&self, first: OffsetDateTime) -> Result<OffsetDateTime> {
		let next = sqlx::query_scalar::<_, Option<PrimitiveDateTime>>(
			r#"SELECT MIN("time") FROM "schedule" WHERE "task_id" = $1"#,
		)
		.bind(TASK)
		.fetch_one(&self.pool)
		.await?;
		if let Some(next) = next {
			return Ok(next.assume_utc());
		}
		sqlx::query(
			r#"INSERT INTO "schedule" ("task_id", "time", "recurring", "data") VALUES ($1, $2, '0 5 * * *', 'null')"#,
		)
		.bind(TASK)
		.bind(cases::utc(first))
		.execute(&self.pool)
		.await?;
		Ok(first)
	}

	pub async fn postpone_cleanup(&self, time: OffsetDateTime) -> Result<()> {
		sqlx::query(r#"UPDATE "schedule" SET "time" = $2 WHERE "task_id" = $1"#)
			.bind(TASK)
			.bind(cases::utc(time))
			.execute(&self.pool)
			.await
			.map(drop)
	}
}

fn texts(guilds: &[Id<GuildMarker>]) -> Vec<String> {
	guilds.iter().map(ToString::to_string).collect()
}
