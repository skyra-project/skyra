use twilight_model::id::{Id, marker::ApplicationMarker};

use crate::{Database, Result, ids};

/// Whose data a database has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Owner {
	Application(Id<ApplicationMarker>),
	/// There is data, but not whose it is. The TypeScript bot does not save it.
	Unknown,
	/// The database is empty.
	Nobody,
}

impl Database {
	pub async fn owner(&self) -> Result<Owner> {
		let id =
			sqlx::query_scalar::<_, String>(r#"SELECT "id" FROM "application""#).fetch_optional(&self.pool).await?;
		Ok(match id {
			Some(id) => Owner::Application(ids::required("id", &id)?),
			None if self.stored_guilds().await?.is_empty() => Owner::Nobody,
			None => Owner::Unknown,
		})
	}

	/// Gives the data to an application.
	pub async fn set_owner(&self, id: Id<ApplicationMarker>) -> Result<()> {
		sqlx::query(
			r#"INSERT INTO "application" ("id") VALUES ($1)
			ON CONFLICT ("is_only") DO UPDATE SET "id" = EXCLUDED."id""#,
		)
		.bind(ids::text(id))
		.execute(&self.pool)
		.await
		.map(drop)
	}
}
