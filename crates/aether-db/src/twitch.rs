use sqlx::{FromRow, Row, postgres::PgRow};
use twilight_model::id::{
	Id,
	marker::{ChannelMarker, GuildMarker},
};

use crate::{Database, Result, ids};

/// What a stream did.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum StreamEvent {
	Started,
	Ended,
}

impl StreamEvent {
	/// What Twitch and the database call it.
	pub fn name(self) -> &'static str {
		match self {
			Self::Started => "stream.online",
			Self::Ended => "stream.offline",
		}
	}

	pub fn opposite(self) -> Self {
		match self {
			Self::Started => Self::Ended,
			Self::Ended => Self::Started,
		}
	}

	pub fn from_name(name: &str) -> Option<Self> {
		[Self::Started, Self::Ended].into_iter().find(|event| event.name() == name)
	}
}

/// What Twitch tells Skyra about.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StreamSubscription {
	pub streamer: String,
	pub event: StreamEvent,
	/// The ID that Twitch gave it.
	pub id: String,
}

/// Where Skyra posts when a stream does something.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StreamNotification {
	pub guild_id: Id<GuildMarker>,
	pub channel_id: Id<ChannelMarker>,
	pub streamer: String,
	pub event: StreamEvent,
	pub message: Option<String>,
}

fn event(row: &PgRow) -> Result<StreamEvent> {
	let name = row.try_get::<String, _>("event")?;
	StreamEvent::from_name(&name).ok_or_else(|| sqlx::Error::ColumnDecode {
		index: "event".into(),
		source: format!("{name:?} is not an event of a stream").into(),
	})
}

impl FromRow<'_, PgRow> for StreamSubscription {
	fn from_row(row: &PgRow) -> Result<Self> {
		Ok(Self { streamer: row.try_get("streamer_id")?, event: event(row)?, id: row.try_get("subscription_id")? })
	}
}

impl FromRow<'_, PgRow> for StreamNotification {
	fn from_row(row: &PgRow) -> Result<Self> {
		Ok(Self {
			guild_id: ids::required("guild_id", row.try_get("guild_id")?)?,
			channel_id: ids::required("channel_id", row.try_get("channel_id")?)?,
			streamer: row.try_get("streamer_id")?,
			event: event(row)?,
			message: row.try_get("message")?,
		})
	}
}

const NOTIFICATIONS: &str = r#"SELECT "guild_id", "channel_id", "message", "streamer_id", "subscription_type"::text AS "event"
	FROM "guild_subscription" JOIN "twitch_subscriptions" ON "id" = "guild_subscription"."subscription_id""#;

impl Database {
	pub async fn stream_subscriptions(&self) -> Result<Vec<StreamSubscription>> {
		sqlx::query_as(
			r#"SELECT "streamer_id", "subscription_id", "subscription_type"::text AS "event" FROM "twitch_subscriptions""#,
		)
		.fetch_all(&self.pool)
		.await
	}

	/// Also replaces the ID that Twitch gave it before.
	pub async fn save_stream_subscription(&self, subscription: &StreamSubscription) -> Result<()> {
		sqlx::query(
			r#"INSERT INTO "twitch_subscriptions" ("streamer_id", "subscription_type", "subscription_id")
			VALUES ($1, $2::twitch_subscriptions_subscription_type_enum, $3)
			ON CONFLICT ("streamer_id", "subscription_type") DO UPDATE SET "subscription_id" = EXCLUDED."subscription_id""#,
		)
		.bind(&subscription.streamer)
		.bind(subscription.event.name())
		.bind(&subscription.id)
		.execute(&self.pool)
		.await
		.map(drop)
	}

	/// Deletes the subscriptions that no guild uses, and returns their IDs.
	pub async fn delete_unused_stream_subscriptions(&self) -> Result<Vec<String>> {
		sqlx::query_scalar(
			r#"DELETE FROM "twitch_subscriptions" WHERE NOT EXISTS (
				SELECT FROM "guild_subscription" WHERE "subscription_id" = "twitch_subscriptions"."id"
			) RETURNING "subscription_id""#,
		)
		.fetch_all(&self.pool)
		.await
	}

	/// The notifications of a guild, by streamer.
	pub async fn guild_notifications(&self, guild: Id<GuildMarker>) -> Result<Vec<StreamNotification>> {
		let query = format!(r#"{NOTIFICATIONS} WHERE "guild_id" = $1 ORDER BY "streamer_id", "channel_id", "event""#);
		sqlx::query_as(sqlx::AssertSqlSafe(query)).bind(ids::text(guild)).fetch_all(&self.pool).await
	}

	/// The notifications of every guild about an event.
	pub async fn stream_notifications(&self, streamer: &str, event: StreamEvent) -> Result<Vec<StreamNotification>> {
		let query = format!(r#"{NOTIFICATIONS} WHERE "streamer_id" = $1 AND "subscription_type"::text = $2"#);
		sqlx::query_as(sqlx::AssertSqlSafe(query)).bind(streamer).bind(event.name()).fetch_all(&self.pool).await
	}

	/// Needs the subscription of its streamer. Returns whether it is new.
	pub async fn add_notification(&self, notification: &StreamNotification) -> Result<bool> {
		let result = sqlx::query(
			r#"INSERT INTO "guild_subscription" ("guild_id", "channel_id", "message", "subscription_id")
			SELECT $1, $2, $3, "id" FROM "twitch_subscriptions"
			WHERE "streamer_id" = $4 AND "subscription_type"::text = $5
			ON CONFLICT DO NOTHING"#,
		)
		.bind(ids::text(notification.guild_id))
		.bind(ids::text(notification.channel_id))
		.bind(&notification.message)
		.bind(&notification.streamer)
		.bind(notification.event.name())
		.execute(&self.pool)
		.await?;
		Ok(result.rows_affected() > 0)
	}

	/// Removes those that match everything that is given, and returns how many.
	pub async fn remove_notifications(
		&self,
		guild: Id<GuildMarker>,
		channel: Option<Id<ChannelMarker>>,
		streamer: Option<&str>,
		event: Option<StreamEvent>,
	) -> Result<u64> {
		let result = sqlx::query(
			r#"DELETE FROM "guild_subscription" USING "twitch_subscriptions"
			WHERE "twitch_subscriptions"."id" = "guild_subscription"."subscription_id" AND "guild_id" = $1
			AND ($2 IS NULL OR "channel_id" = $2) AND ($3 IS NULL OR "streamer_id" = $3)
			AND ($4 IS NULL OR "subscription_type"::text = $4)"#,
		)
		.bind(ids::text(guild))
		.bind(channel.map(ids::text))
		.bind(streamer)
		.bind(event.map(StreamEvent::name))
		.execute(&self.pool)
		.await?;
		Ok(result.rows_affected())
	}
}
