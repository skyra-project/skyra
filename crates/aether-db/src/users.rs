use twilight_model::id::{Id, marker::UserMarker};

use crate::{Database, Result, ids};

impl Database {
	/// Whether the user wants a DM when a moderator acts on them. Users without
	/// a row do.
	pub async fn moderation_dm(&self, user: Id<UserMarker>) -> Result<bool> {
		sqlx::query_scalar(r#"SELECT "moderation_dm" FROM "user" WHERE "id" = $1"#)
			.bind(ids::text(user))
			.fetch_optional(&self.pool)
			.await
			.map(|enabled| enabled.unwrap_or(true))
	}

	/// Keeps a row only for users who turned the DMs off, so the table does not
	/// collect IDs of users on the default.
	pub async fn set_moderation_dm(&self, user: Id<UserMarker>, enabled: bool) -> Result<()> {
		let query = if enabled {
			sqlx::query(r#"DELETE FROM "user" WHERE "id" = $1"#)
		} else {
			sqlx::query(
				r#"INSERT INTO "user" ("id", "moderation_dm") VALUES ($1, false)
				ON CONFLICT ("id") DO UPDATE SET "moderation_dm" = false"#,
			)
		};
		query.bind(ids::text(user)).execute(&self.pool).await.map(drop)
	}
}
