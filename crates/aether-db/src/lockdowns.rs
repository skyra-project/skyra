use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Row, postgres::PgRow, types::Json};
use time::{Duration, OffsetDateTime, PrimitiveDateTime, macros::datetime};
use twilight_model::{
	guild::Permissions,
	id::{
		Id,
		marker::{ChannelMarker, GuildMarker, RoleMarker, UserMarker},
	},
};

use crate::{Database, Result, cases, ids};

const TASK: &str = "moderationEndLockdown";
/// The `time` of the lockdowns that nobody ends but a moderator. They are kept
/// for the permissions to give back.
const NEVER: OffsetDateTime = datetime!(9999-01-01 0:00 UTC);

/// The `data` of a lockdown in `schedule`, as the TypeScript bot writes it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Lockdown {
	pub guild_id: Id<GuildMarker>,
	/// Who started it.
	pub user_id: Id<UserMarker>,
	/// The TypeScript bot decides by this what is locked.
	#[serde(rename = "type")]
	kind: u8,
	#[serde(flatten)]
	pub locked: Locked,
	/// Only for categories: the channels that were synced with it when it was
	/// locked. Any change to one ends that, so Discord does not unlock it along
	/// with the category.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub synced_channel_ids: Option<Vec<Id<ChannelMarker>>>,
}

/// What is locked, and what to give back.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
// The one with the most fields comes first, as the others would fit it too.
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Locked {
	Channel {
		channel_id: Id<ChannelMarker>,
		role_id: Id<RoleMarker>,
		/// What the lockdown denied.
		#[serde(with = "number")]
		permissions_applied: Permissions,
		/// Out of those, what the channel allowed or denied the role before.
		#[serde(with = "number")]
		permissions_original_allow: Permissions,
		#[serde(with = "number")]
		permissions_original_deny: Permissions,
		/// Whether Skyra gave herself access, to be able to unlock it.
		granted_access: bool,
	},
	Guild {
		role_id: Id<RoleMarker>,
		/// Out of the permissions that a lockdown removes, those of the role.
		#[serde(with = "number")]
		permissions_original: Permissions,
	},
	Thread {
		channel_id: Id<ChannelMarker>,
	},
}

/// What was deleted, to end its lockdowns.
#[derive(Clone, Copy, Debug)]
pub enum Deleted {
	Channel(Id<ChannelMarker>),
	Role(Id<RoleMarker>),
}

#[derive(Clone, Debug)]
pub struct SavedLockdown {
	pub id: i32,
	/// `None` when only a moderator ends it.
	pub ends_at: Option<OffsetDateTime>,
	/// How often Skyra tried to end it in vain.
	pub retries: u32,
	pub lockdown: Lockdown,
}

impl Lockdown {
	pub fn new(guild_id: Id<GuildMarker>, user_id: Id<UserMarker>, locked: Locked) -> Self {
		let kind = match locked {
			Locked::Guild { .. } => 0,
			Locked::Channel { .. } => 1,
			Locked::Thread { .. } => 2,
		};
		Self { guild_id, user_id, kind, locked, synced_channel_ids: None }
	}
}

impl Database {
	pub async fn lockdowns(&self, guild: Id<GuildMarker>) -> Result<Vec<SavedLockdown>> {
		let rows = sqlx::query(
			r#"SELECT "id", "time", "data" FROM "schedule" WHERE "task_id" = $1 AND "data"->>'guildId' = $2 ORDER BY "id""#,
		)
		.bind(TASK)
		.bind(ids::text(guild))
		.fetch_all(&self.pool)
		.await?;
		Ok(rows.iter().filter_map(read).collect())
	}

	/// The lockdowns to end at `now`, oldest first. Those that cannot be read wait
	/// for a version that can.
	pub async fn due_lockdowns(&self, now: OffsetDateTime, limit: i64) -> Result<Vec<SavedLockdown>> {
		let rows = sqlx::query(
			r#"SELECT "id", "time", "data" FROM "schedule" WHERE "task_id" = $1 AND "time" <= $2
			ORDER BY "time", "id" LIMIT $3"#,
		)
		.bind(TASK)
		.bind(cases::utc(now))
		.bind(limit)
		.fetch_all(&self.pool)
		.await?;
		let mut lockdowns = Vec::with_capacity(rows.len());
		for row in &rows {
			match read(row) {
				Some(lockdown) => lockdowns.push(lockdown),
				None => self.postpone_task(row.try_get("id")?, now + Duration::DAY).await?,
			}
		}
		Ok(lockdowns)
	}

	/// Tries to end a lockdown again later, and counts it.
	pub async fn retry_lockdown(&self, id: i32, time: OffsetDateTime) -> Result<()> {
		sqlx::query(
			r#"UPDATE "schedule" SET "time" = $2, "data" = jsonb_set("data", '{scheduleRetryCount}',
				to_jsonb(coalesce(("data"->>'scheduleRetryCount')::int, 0) + 1)) WHERE "id" = $1"#,
		)
		.bind(id)
		.bind(cases::utc(time))
		.execute(&self.pool)
		.await
		.map(drop)
	}

	/// Makes the lockdowns of a deleted channel or role due now, as some have no
	/// end. A channel can have the same ID as the guild, and so as `@everyone`.
	pub async fn hasten_lockdowns(&self, guild: Id<GuildMarker>, deleted: Deleted) -> Result<()> {
		let (key, id) = match deleted {
			Deleted::Channel(id) => ("channelId", id.get()),
			Deleted::Role(id) => ("roleId", id.get()),
		};
		sqlx::query(
			r#"UPDATE "schedule" SET "time" = $4 WHERE "task_id" = $1 AND "data"->>'guildId' = $2 AND "time" > $4
			AND "data"->>$5 = $3"#,
		)
		.bind(TASK)
		.bind(ids::text(guild))
		.bind(id.to_string())
		.bind(cases::utc(OffsetDateTime::now_utc()))
		.bind(key)
		.execute(&self.pool)
		.await
		.map(drop)
	}

	/// Changes what a saved lockdown gives back.
	pub async fn update_lockdown(&self, id: i32, lockdown: &Lockdown) -> Result<()> {
		sqlx::query(r#"UPDATE "schedule" SET "data" = "data" || $2 WHERE "id" = $1"#)
			.bind(id)
			.bind(Json(lockdown))
			.execute(&self.pool)
			.await
			.map(drop)
	}

	/// Saves a lockdown in place of others, all or nothing. Returns its row.
	pub async fn save_lockdown(
		&self,
		lockdown: &Lockdown,
		ends_at: Option<OffsetDateTime>,
		replaces: &[i32],
	) -> Result<i32> {
		let mut transaction = self.pool.begin().await?;
		sqlx::query(r#"DELETE FROM "schedule" WHERE "id" = ANY($1)"#).bind(replaces).execute(&mut *transaction).await?;
		let id = sqlx::query_scalar(
			r#"INSERT INTO "schedule" ("task_id", "time", "data") VALUES ($1, $2, $3) RETURNING "id""#,
		)
		.bind(TASK)
		.bind(cases::utc(ends_at.unwrap_or(NEVER)))
		.bind(Json(lockdown))
		.fetch_one(&mut *transaction)
		.await?;
		transaction.commit().await?;
		Ok(id)
	}
}

fn read(row: &PgRow) -> Option<SavedLockdown> {
	let result = (|| {
		let ends_at = row.try_get::<PrimitiveDateTime, _>("time")?.assume_utc();
		let data = row.try_get::<Json<Value>, _>("data")?.0;
		let retries = data["scheduleRetryCount"].as_u64().and_then(|retries| retries.try_into().ok()).unwrap_or(0);
		let lockdown = serde_json::from_value(data).map_err(|error| sqlx::Error::Decode(error.into()))?;
		let ends_at = (ends_at < NEVER).then_some(ends_at);
		Ok::<_, sqlx::Error>(SavedLockdown { id: row.try_get("id")?, ends_at, retries, lockdown })
	})();
	result.inspect_err(|error| tracing::error!(%error, "skipped a lockdown that cannot be read")).ok()
}

/// Permissions as a number, because JavaScript wrote them.
mod number {
	use serde::{Deserialize, Deserializer, Serializer};
	use twilight_model::guild::Permissions;

	pub fn serialize<S: Serializer>(permissions: &Permissions, serializer: S) -> Result<S::Ok, S::Error> {
		serializer.serialize_u64(permissions.bits())
	}

	pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Permissions, D::Error> {
		u64::deserialize(deserializer).map(Permissions::from_bits_retain)
	}
}

#[test]
fn reads_what_the_typescript_bot_writes() {
	for (json, kind) in [
		(r#"{"type":0,"guildId":"1","userId":"2","roleId":"1","permissionsOriginal":274877908992}"#, 0),
		(
			r#"{"type":1,"guildId":"1","userId":"2","channelId":"3","roleId":"1","permissionsApplied":377957124096,"permissionsOriginalAllow":2048,"permissionsOriginalDeny":0,"grantedAccess":false}"#,
			1,
		),
		(
			r#"{"type":1,"guildId":"1","userId":"2","channelId":"3","roleId":"1","permissionsApplied":2048,"permissionsOriginalAllow":0,"permissionsOriginalDeny":0,"grantedAccess":true,"syncedChannelIds":["4","5"]}"#,
			1,
		),
		(r#"{"type":2,"guildId":"1","userId":"2","channelId":"3"}"#, 2),
	] {
		let lockdown = serde_json::from_str::<Lockdown>(json).unwrap();
		let synced_channel_ids = lockdown.synced_channel_ids.clone();
		let new = Lockdown::new(lockdown.guild_id, lockdown.user_id, lockdown.locked);
		assert_eq!(Lockdown { synced_channel_ids, ..new }, lockdown);
		assert_eq!(lockdown.kind, kind);
		let value = serde_json::to_value(&lockdown).unwrap();
		assert_eq!(value, serde_json::from_str::<Value>(json).unwrap());
	}
}
