use bitflags::bitflags;
use serde_json::Value;
use sqlx::{PgConnection, Row, postgres::PgRow, types::Json};
use time::{Duration, OffsetDateTime, PrimitiveDateTime};
use twilight_model::id::{
	Id,
	marker::{ChannelMarker, GuildMarker, MessageMarker, RoleMarker, UserMarker},
};

use crate::{Database, Result, ids, schedule::ModerationTask};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(i16)]
pub enum CaseKind {
	Ban = 0,
	Kick = 1,
	Mute = 2,
	Softban = 3,
	VoiceKick = 4,
	VoiceMute = 5,
	Warning = 6,
	RestrictedReaction = 7,
	RestrictedEmbed = 8,
	RestrictedAttachment = 9,
	RestrictedVoice = 10,
	SetNickname = 11,
	RoleAdd = 12,
	RoleRemove = 13,
	RestrictedEmoji = 14,
	Timeout = 15,
	/// Something that moderators want to remember about a user, and that only
	/// they may see.
	Note = 16,
}

impl CaseKind {
	pub const ALL: [Self; 17] = [
		Self::Ban,
		Self::Kick,
		Self::Mute,
		Self::Softban,
		Self::VoiceKick,
		Self::VoiceMute,
		Self::Warning,
		Self::RestrictedReaction,
		Self::RestrictedEmbed,
		Self::RestrictedAttachment,
		Self::RestrictedVoice,
		Self::SetNickname,
		Self::RoleAdd,
		Self::RoleRemove,
		Self::RestrictedEmoji,
		Self::Timeout,
		Self::Note,
	];

	pub fn from_i16(kind: i16) -> Option<Self> {
		Self::ALL.get(usize::try_from(kind).ok()?).copied()
	}

	/// The task that ends the action, or `None` when it cannot be undone.
	pub fn end_task(self) -> Option<&'static str> {
		Some(match self {
			Self::Ban => "moderationEndBan",
			Self::Mute => "moderationEndMute",
			Self::VoiceMute => "moderationEndVoiceMute",
			Self::Warning => "moderationEndWarning",
			Self::RestrictedReaction => "moderationEndRestrictionReaction",
			Self::RestrictedEmbed => "moderationEndRestrictionEmbed",
			Self::RestrictedAttachment => "moderationEndRestrictionAttachment",
			Self::RestrictedVoice => "moderationEndRestrictionVoice",
			Self::RestrictedEmoji => "moderationEndRestrictionEmoji",
			Self::SetNickname => "moderationEndSetNickname",
			Self::RoleAdd => "moderationEndAddRole",
			Self::RoleRemove => "moderationEndRemoveRole",
			Self::Timeout => "moderationEndTimeout",
			Self::Kick | Self::Softban | Self::VoiceKick | Self::Note => return None,
		})
	}
}

bitflags! {
	#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
	pub struct CaseFlags: i16 {
		const UNDO = 1 << 0;
		/// Set exactly when the case has a duration.
		const TEMPORARY = 1 << 1;
		const FAST = 1 << 2;
		const ARCHIVED = 1 << 3;
		const COMPLETED = 1 << 4;
	}
}

#[derive(Clone, Debug, PartialEq)]
pub struct Case {
	pub id: i32,
	pub guild_id: Id<GuildMarker>,
	/// `None` for cases imported before September 2018.
	pub created_at: Option<OffsetDateTime>,
	pub duration: Option<Duration>,
	pub extra_data: Option<Value>,
	pub moderator_id: Id<UserMarker>,
	pub user_id: Option<Id<UserMarker>>,
	pub reason: Option<String>,
	pub image_url: Option<String>,
	/// `None` for a type that Aether does not know.
	pub kind: Option<CaseKind>,
	pub flags: CaseFlags,
	/// The message about it in the moderation log.
	pub log: Option<(Id<ChannelMarker>, Id<MessageMarker>)>,
}

impl Case {
	/// Whether the action was neither lifted nor left alone since.
	pub fn is_open(&self) -> bool {
		!self.flags.intersects(CLOSED)
	}

	pub fn expires_at(&self) -> Option<OffsetDateTime> {
		self.created_at?.checked_add(self.duration?)
	}

	/// When Skyra has to act on the case after `last`: at its end, or a day
	/// before Discord ends a timeout that has to last longer.
	pub fn next_run(&self, last: OffsetDateTime) -> Option<OffsetDateTime> {
		let end = self.expires_at()?;
		let is_long = self.kind == Some(CaseKind::Timeout) && end - last > MAXIMUM_TIMEOUT;
		Some(if is_long { last + MAXIMUM_TIMEOUT - Duration::DAY } else { end })
	}
}

/// The open cases that a new one replaces, such as the previous temporary ban.
#[derive(Clone, Copy, Debug)]
pub struct Completes<'a> {
	pub kinds: &'a [CaseKind],
	/// For role cases, only those about this role.
	pub role: Option<Id<RoleMarker>>,
}

#[derive(Clone, Copy, Debug)]
pub struct NewCase<'a> {
	pub guild_id: Id<GuildMarker>,
	pub user_id: Id<UserMarker>,
	pub moderator_id: Id<UserMarker>,
	pub kind: CaseKind,
	/// When the action began.
	pub created_at: OffsetDateTime,
	/// Whether this lifts the action instead of applying it.
	pub undo: bool,
	/// The case that this one ends.
	pub ends: Option<i32>,
	pub duration: Option<Duration>,
	pub reason: Option<&'a str>,
	pub extra_data: Option<&'a Value>,
	pub completes: Option<Completes<'a>>,
}

/// Which cases to read. By default all of them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CaseFilter {
	pub user: Option<Id<UserMarker>>,
	pub kind: Option<CaseKind>,
	/// Only those that still have to end.
	pub is_pending: bool,
	/// Leaves the notes out, for what others may see.
	pub without_notes: bool,
}

/// The first parameters are the guild and the fields of a [`CaseFilter`].
const FILTER: &str = r#""guild_id" = $1 AND ($2::varchar IS NULL OR "user_id" = $2)
	AND ($3::smallint IS NULL OR "type" = $3)
	AND ($4::smallint IS NULL OR ("duration" > 0 AND "metadata" & $4 = 0))
	AND ($5::smallint IS NULL OR "type" != $5)"#;

#[derive(Clone, Debug)]
pub struct CreatedCase {
	pub case: Case,
	/// The cases it completed. Their schedule rows are gone.
	pub completed: Vec<i32>,
}

#[derive(Debug, thiserror::Error)]
pub enum CaseError {
	#[error("the case does not exist")]
	NotFound,
	#[error("the action has no undo, or Discord holds its expiry")]
	DurationNotEditable,
	#[error("the case is archived or already completed")]
	Closed,
	#[error("the new end is in the past")]
	InPast,
	#[error(transparent)]
	Database(#[from] sqlx::Error),
}

/// The cases that Skyra has nothing to end for.
const CLOSED: CaseFlags = CaseFlags::UNDO.union(CaseFlags::ARCHIVED).union(CaseFlags::COMPLETED);

/// How long Discord keeps a timeout at most. A longer one is set again before
/// that, see [`Case::next_run`].
pub const MAXIMUM_TIMEOUT: Duration = Duration::days(28);

const COLUMNS: &str = r#""case_id", "guild_id", "created_at", "duration", "extra_data", "moderator_id", "user_id", "reason", "type", "metadata""#;
const LOG_COLUMNS: &str = r#""image_url", "log_channel_id", "log_message_id""#;

impl Database {
	/// Creates a case, completes the ones it replaces, schedules its end and
	/// forgets that the action was unfinished, all or nothing.
	pub async fn create_case(&self, new: NewCase<'_>) -> Result<CreatedCase> {
		let mut transaction = self.pool.begin().await?;
		lock_guild(&mut transaction, new.guild_id).await?;

		let mut completed = match new.completes {
			Some(completes) => {
				complete_open(&mut transaction, new.guild_id, new.user_id, completes, new.created_at).await?
			}
			None => vec![],
		};
		if let Some(id) = new.ends.filter(|id| !completed.contains(id)) {
			sqlx::query(
				r#"UPDATE "moderation" SET "metadata" = "metadata" | $3 WHERE "guild_id" = $1 AND "case_id" = $2"#,
			)
			.bind(ids::text(new.guild_id))
			.bind(id)
			.bind(CaseFlags::COMPLETED.bits())
			.execute(&mut *transaction)
			.await?;
			unschedule(&mut transaction, new.guild_id, &[id]).await?;
			completed.push(id);
		}

		let duration = new.duration.filter(|duration| duration.is_positive());
		let mut flags = CaseFlags::empty();
		flags.set(CaseFlags::UNDO, new.undo);
		flags.set(CaseFlags::TEMPORARY, duration.is_some());
		let query = format!(
			r#"INSERT INTO "moderation" ({COLUMNS})
			SELECT GREATEST(MAX("case_id"), (SELECT "case_id" FROM "deleted_case" WHERE "guild_id" = $1), 0) + 1, $1, $2, $3, $4, $5, $6, $7, $8, $9
			FROM "moderation" WHERE "guild_id" = $1
			RETURNING {COLUMNS}, {LOG_COLUMNS}"#
		);
		let row = sqlx::query(sqlx::AssertSqlSafe(query))
			.bind(ids::text(new.guild_id))
			.bind(utc(new.created_at))
			.bind(duration.map(milliseconds))
			.bind(new.extra_data.map(Json))
			.bind(ids::text(new.moderator_id))
			.bind(ids::text(new.user_id))
			.bind(new.reason)
			.bind(new.kind as i16)
			.bind(flags.bits())
			.fetch_one(&mut *transaction)
			.await?;
		let case = read(&row)?;

		if !new.undo {
			schedule_end(&mut transaction, &case).await?;
		}
		sqlx::query(
			r#"DELETE FROM "unfinished_action" WHERE "guild_id" = $1 AND "user_id" = $2 AND "created_at" = $3"#,
		)
		.bind(ids::text(new.guild_id))
		.bind(ids::text(new.user_id))
		.bind(utc(new.created_at))
		.execute(&mut *transaction)
		.await?;
		transaction.commit().await?;
		Ok(CreatedCase { case, completed })
	}

	/// Completes the open cases that someone replaced or lifted without a case,
	/// if they began before `time`.
	pub async fn complete_cases(
		&self,
		guild: Id<GuildMarker>,
		user: Id<UserMarker>,
		completes: Completes<'_>,
		time: OffsetDateTime,
	) -> Result<Vec<i32>> {
		let mut transaction = self.pool.begin().await?;
		lock_guild(&mut transaction, guild).await?;
		let completed = complete_open(&mut transaction, guild, user, completes, time).await?;
		transaction.commit().await?;
		Ok(completed)
	}

	pub async fn case(&self, guild: Id<GuildMarker>, id: i32) -> Result<Option<Case>> {
		let query =
			format!(r#"SELECT {COLUMNS}, {LOG_COLUMNS} FROM "moderation" WHERE "guild_id" = $1 AND "case_id" = $2"#);
		let row =
			sqlx::query(sqlx::AssertSqlSafe(query)).bind(ids::text(guild)).bind(id).fetch_optional(&self.pool).await?;
		row.as_ref().map(read).transpose()
	}

	/// The user's latest case of this kind, about this role if there is one.
	/// Archived cases do not count.
	pub async fn latest_case(
		&self,
		guild: Id<GuildMarker>,
		user: Id<UserMarker>,
		kind: CaseKind,
		role: Option<Id<RoleMarker>>,
	) -> Result<Option<Case>> {
		let query = format!(
			r#"SELECT {COLUMNS}, {LOG_COLUMNS} FROM "moderation"
			WHERE "guild_id" = $1 AND "user_id" = $2 AND "type" = $3 AND "metadata" & $4 = 0
				AND ($5::text IS NULL OR "extra_data"->>'role' = $5)
			ORDER BY "case_id" DESC LIMIT 1"#
		);
		let row = sqlx::query(sqlx::AssertSqlSafe(query))
			.bind(ids::text(guild))
			.bind(ids::text(user))
			.bind(kind as i16)
			.bind(CaseFlags::ARCHIVED.bits())
			.bind(role.map(ids::text))
			.fetch_optional(&self.pool)
			.await?;
		row.as_ref().map(read).transpose()
	}

	/// A page of a guild's cases, newest first.
	pub async fn cases(
		&self,
		guild: Id<GuildMarker>,
		filter: CaseFilter,
		limit: i64,
		offset: i64,
	) -> Result<Vec<Case>> {
		let query = format!(
			r#"SELECT {COLUMNS}, {LOG_COLUMNS} FROM "moderation"
			WHERE {FILTER} ORDER BY "case_id" DESC LIMIT $6 OFFSET $7"#
		);
		let rows = sqlx::query(sqlx::AssertSqlSafe(query))
			.bind(ids::text(guild))
			.bind(filter.user.map(ids::text))
			.bind(filter.kind.map(|kind| kind as i16))
			.bind(filter.is_pending.then_some(CLOSED.bits()))
			.bind(filter.without_notes.then_some(CaseKind::Note as i16))
			.bind(limit)
			.bind(offset)
			.fetch_all(&self.pool)
			.await?;
		rows.iter().map(read).collect()
	}

	/// How many cases there are of each kind. Those that lift an action or are
	/// archived count together, as `None`.
	pub async fn count_cases(
		&self,
		guild: Id<GuildMarker>,
		filter: CaseFilter,
	) -> Result<Vec<(Option<CaseKind>, i64)>> {
		let query = format!(
			r#"SELECT CASE WHEN "metadata" & $6 = 0 THEN "type" END, COUNT(*) FROM "moderation"
			WHERE {FILTER} GROUP BY 1 ORDER BY 2 DESC, 1"#
		);
		let rows = sqlx::query_as::<_, (Option<i16>, i64)>(sqlx::AssertSqlSafe(query))
			.bind(ids::text(guild))
			.bind(filter.user.map(ids::text))
			.bind(filter.kind.map(|kind| kind as i16))
			.bind(filter.is_pending.then_some(CLOSED.bits()))
			.bind(filter.without_notes.then_some(CaseKind::Note as i16))
			.bind((CaseFlags::UNDO | CaseFlags::ARCHIVED).bits())
			.fetch_all(&self.pool)
			.await?;
		Ok(rows.into_iter().map(|(kind, count)| (kind.and_then(CaseKind::from_i16), count)).collect())
	}

	/// Remembers the message about a case in the moderation log, and the image
	/// that it holds. A deleted case may have left its number to another one,
	/// which the time tells apart.
	pub async fn set_case_log(
		&self,
		case: &Case,
		channel: Id<ChannelMarker>,
		message: Id<MessageMarker>,
		image: Option<&str>,
	) -> Result<()> {
		sqlx::query(
			r#"UPDATE "moderation"
			SET "log_channel_id" = $3, "log_message_id" = $4, "image_url" = COALESCE($5, "image_url")
			WHERE "guild_id" = $1 AND "case_id" = $2 AND "created_at" IS NOT DISTINCT FROM $6"#,
		)
		.bind(ids::text(case.guild_id))
		.bind(case.id)
		.bind(ids::text(channel))
		.bind(ids::text(message))
		.bind(image)
		.bind(case.created_at.map(utc))
		.execute(&self.pool)
		.await
		.map(drop)
	}

	/// Changes what Skyra has to remember about a case.
	pub async fn set_case_data(&self, case: &Case, data: &Value) -> Result<()> {
		sqlx::query(
			r#"UPDATE "moderation" SET "extra_data" = $3
			WHERE "guild_id" = $1 AND "case_id" = $2 AND "created_at" IS NOT DISTINCT FROM $4"#,
		)
		.bind(ids::text(case.guild_id))
		.bind(case.id)
		.bind(Json(data))
		.bind(case.created_at.map(utc))
		.execute(&self.pool)
		.await
		.map(drop)
	}

	pub async fn edit_case_reason(
		&self,
		guild: Id<GuildMarker>,
		id: i32,
		reason: Option<&str>,
	) -> Result<Case, CaseError> {
		let query = format!(
			r#"UPDATE "moderation" SET "reason" = $3 WHERE "guild_id" = $1 AND "case_id" = $2 RETURNING {COLUMNS}, {LOG_COLUMNS}"#
		);
		let row = sqlx::query(sqlx::AssertSqlSafe(query))
			.bind(ids::text(guild))
			.bind(id)
			.bind(reason)
			.fetch_optional(&self.pool)
			.await?;
		Ok(read(&row.ok_or(CaseError::NotFound)?)?)
	}

	/// Changes when an action ends. `None` makes it permanent.
	pub async fn edit_case_duration(
		&self,
		guild: Id<GuildMarker>,
		id: i32,
		duration: Option<Duration>,
	) -> Result<Case, CaseError> {
		let mut transaction = self.pool.begin().await?;
		lock_guild(&mut transaction, guild).await?;
		let query =
			format!(r#"SELECT {COLUMNS}, {LOG_COLUMNS} FROM "moderation" WHERE "guild_id" = $1 AND "case_id" = $2"#);
		let row = sqlx::query(sqlx::AssertSqlSafe(query))
			.bind(ids::text(guild))
			.bind(id)
			.fetch_optional(&mut *transaction)
			.await?;
		let mut case = read(&row.ok_or(CaseError::NotFound)?)?;

		if case.flags.contains(CaseFlags::UNDO)
			|| case.kind.is_none_or(|kind| kind == CaseKind::Timeout || kind.end_task().is_none())
		{
			return Err(CaseError::DurationNotEditable);
		}
		if case.flags.intersects(CaseFlags::ARCHIVED | CaseFlags::COMPLETED) {
			return Err(CaseError::Closed);
		}
		case.duration = duration.filter(|duration| duration.is_positive());
		case.flags.set(CaseFlags::TEMPORARY, case.duration.is_some());
		if case.duration.is_some() && case.expires_at().is_none_or(|end| end <= OffsetDateTime::now_utc()) {
			return Err(CaseError::InPast);
		}

		sqlx::query(
			r#"UPDATE "moderation" SET "duration" = $3, "metadata" = $4 WHERE "guild_id" = $1 AND "case_id" = $2"#,
		)
		.bind(ids::text(guild))
		.bind(id)
		.bind(case.duration.map(milliseconds))
		.bind(case.flags.bits())
		.execute(&mut *transaction)
		.await?;
		unschedule(&mut transaction, guild, &[id]).await?;
		schedule_end(&mut transaction, &case).await?;
		transaction.commit().await?;
		Ok(case)
	}

	/// Archives or completes a case. Either way Skyra no longer ends the action.
	pub async fn close_case(&self, guild: Id<GuildMarker>, id: i32, flag: CaseFlags) -> Result<Case, CaseError> {
		let mut transaction = self.pool.begin().await?;
		lock_guild(&mut transaction, guild).await?;
		let query = format!(
			r#"UPDATE "moderation" SET "metadata" = "metadata" | $3
			WHERE "guild_id" = $1 AND "case_id" = $2 RETURNING {COLUMNS}, {LOG_COLUMNS}"#
		);
		let row = sqlx::query(sqlx::AssertSqlSafe(query))
			.bind(ids::text(guild))
			.bind(id)
			.bind(flag.bits())
			.fetch_optional(&mut *transaction)
			.await?;
		let case = read(&row.ok_or(CaseError::NotFound)?)?;
		unschedule(&mut transaction, guild, &[id]).await?;
		transaction.commit().await?;
		Ok(case)
	}

	pub async fn delete_case(&self, guild: Id<GuildMarker>, id: i32) -> Result<(), CaseError> {
		let mut transaction = self.pool.begin().await?;
		lock_guild(&mut transaction, guild).await?;
		let deleted = sqlx::query(r#"DELETE FROM "moderation" WHERE "guild_id" = $1 AND "case_id" = $2"#)
			.bind(ids::text(guild))
			.bind(id)
			.execute(&mut *transaction)
			.await?;
		if deleted.rows_affected() == 0 {
			return Err(CaseError::NotFound);
		}
		sqlx::query(
			r#"INSERT INTO "deleted_case" ("guild_id", "case_id") VALUES ($1, $2)
			ON CONFLICT ("guild_id") DO UPDATE SET "case_id" = GREATEST("deleted_case"."case_id", $2)"#,
		)
		.bind(ids::text(guild))
		.bind(id)
		.execute(&mut *transaction)
		.await?;
		unschedule(&mut transaction, guild, &[id]).await?;
		transaction.commit().await?;
		Ok(())
	}
}

/// Makes the changes of a guild's cases wait for each other. It is a separate
/// statement on purpose: the next one has to see what the previous holder
/// committed.
async fn lock_guild(connection: &mut PgConnection, guild: Id<GuildMarker>) -> Result<()> {
	sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(ids::lock_key(guild)).execute(connection).await.map(drop)
}

async fn complete_open(
	connection: &mut PgConnection,
	guild: Id<GuildMarker>,
	user: Id<UserMarker>,
	completes: Completes<'_>,
	time: OffsetDateTime,
) -> Result<Vec<i32>> {
	let completed = sqlx::query_scalar(
		r#"UPDATE "moderation" SET "metadata" = "metadata" | $1
		WHERE "guild_id" = $2 AND "user_id" = $3 AND "type" = ANY($4)
			AND "duration" > 0 AND "metadata" & $5 = 0
			AND ($6::text IS NULL OR "extra_data"->>'role' = $6)
			AND ("created_at" IS NULL OR "created_at" <= $7)
		RETURNING "case_id""#,
	)
	.bind(CaseFlags::COMPLETED.bits())
	.bind(ids::text(guild))
	.bind(ids::text(user))
	.bind(completes.kinds.iter().map(|kind| *kind as i16).collect::<Vec<_>>())
	.bind(CLOSED.bits())
	.bind(completes.role.map(ids::text))
	.bind(utc(time))
	.fetch_all(&mut *connection)
	.await?;
	unschedule(connection, guild, &completed).await?;
	Ok(completed)
}

async fn schedule_end(connection: &mut PgConnection, case: &Case) -> Result<()> {
	let (Some(task), Some(time), Some(duration), Some(user_id)) = (
		case.kind.and_then(CaseKind::end_task),
		case.created_at.and_then(|created_at| case.next_run(created_at)),
		case.duration,
		case.user_id,
	) else {
		return Ok(());
	};
	let data = ModerationTask {
		case_id: case.id,
		user_id,
		guild_id: case.guild_id,
		kind: case.kind.map(|kind| kind as i16),
		duration: milliseconds(duration),
		extra_data: case.extra_data.clone(),
		retry_count: None,
	};
	sqlx::query(r#"INSERT INTO "schedule" ("task_id", "time", "data") VALUES ($1, $2, $3)"#)
		.bind(task)
		.bind(utc(time))
		.bind(Json(data))
		.execute(connection)
		.await
		.map(drop)
}

async fn unschedule(connection: &mut PgConnection, guild: Id<GuildMarker>, cases: &[i32]) -> Result<()> {
	if cases.is_empty() {
		return Ok(());
	}
	sqlx::query(
		r#"DELETE FROM "schedule" WHERE "task_id" LIKE 'moderationEnd%'
			AND "data"->>'guildID' = $1 AND ("data"->>'caseID')::int = ANY($2)"#,
	)
	.bind(ids::text(guild))
	.bind(cases)
	.execute(connection)
	.await
	.map(drop)
}

fn read(row: &PgRow) -> Result<Case> {
	Ok(Case {
		id: row.try_get("case_id")?,
		guild_id: ids::required("guild_id", row.try_get("guild_id")?)?,
		created_at: row.try_get::<Option<PrimitiveDateTime>, _>("created_at")?.map(PrimitiveDateTime::assume_utc),
		duration: row.try_get::<Option<i64>, _>("duration")?.map(Duration::milliseconds),
		extra_data: row
			.try_get::<Option<Json<Value>>, _>("extra_data")?
			.map(|data| data.0)
			.filter(|data| !data.is_null()),
		moderator_id: ids::required("moderator_id", row.try_get("moderator_id")?)?,
		user_id: row.try_get::<Option<&str>, _>("user_id")?.and_then(ids::parse),
		reason: row.try_get("reason")?,
		image_url: row.try_get("image_url")?,
		kind: CaseKind::from_i16(row.try_get("type")?),
		flags: CaseFlags::from_bits_retain(row.try_get("metadata")?),
		log: row
			.try_get::<Option<&str>, _>("log_channel_id")?
			.and_then(ids::parse)
			.zip(row.try_get::<Option<&str>, _>("log_message_id")?.and_then(ids::parse)),
	})
}

/// The columns have no time zone and hold UTC.
pub(crate) fn utc(time: OffsetDateTime) -> PrimitiveDateTime {
	PrimitiveDateTime::new(time.date(), time.time())
}

fn milliseconds(duration: Duration) -> i64 {
	duration.whole_milliseconds().try_into().unwrap_or(i64::MAX)
}
