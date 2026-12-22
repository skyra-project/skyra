//! Discord's audit log.

use serde::Deserialize;
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime};
use twilight_model::{
	guild::{Permissions, audit_log::AuditLogEventType},
	id::{
		Id,
		marker::{AuditLogEntryMarker, GuildMarker, RoleMarker, UserMarker},
	},
};
use twilight_util::snowflake::Snowflake;

use crate::{bot::Bot, moderation::ModerationError};

/// How many pages to read at most, with 100 entries each.
const PAGES: usize = 10;

/// How long Discord keeps the entries.
const KEPT: Duration = Duration::days(45);

/// Twilight's own type reads all of a page or nothing, and does not know every
/// change that Discord sends.
#[derive(Deserialize)]
struct Page {
	audit_log_entries: Vec<Entry>,
	/// Those who did it, and others.
	#[serde(default)]
	users: Vec<Author>,
}

#[derive(Deserialize)]
struct Author {
	id: Id<UserMarker>,
	#[serde(default)]
	bot: bool,
}

#[derive(Deserialize)]
pub struct Entry {
	id: Id<AuditLogEntryMarker>,
	pub user_id: Option<Id<UserMarker>>,
	/// Whether an app did it.
	#[serde(skip)]
	pub is_by_bot: bool,
	target_id: Option<String>,
	#[serde(default)]
	changes: Vec<Change>,
}

#[derive(Deserialize)]
struct Change {
	key: String,
	#[serde(default)]
	new_value: Value,
}

impl Entry {
	pub fn has(&self, key: &str) -> bool {
		self.changes.iter().any(|change| change.key == key)
	}

	/// Whether it changed something to this. Nothing is `null`.
	pub fn has_new(&self, key: &str, value: &Value) -> bool {
		self.changes.iter().any(|change| change.key == key && change.new_value == *value)
	}

	/// Whether it gave or took a role.
	pub fn has_role(&self, role: Id<RoleMarker>, given: bool) -> bool {
		let key = if given { "$add" } else { "$remove" };
		let changes = self.changes.iter().filter(|change| change.key == key);
		let roles = changes.filter_map(|change| change.new_value.as_array()).flatten();
		roles.filter_map(|role| role.get("id")).any(|id| *id == json!(role))
	}
}

impl Bot {
	/// Whether the audit log has such an entry about a user since then. `None`
	/// when Skyra cannot find out.
	pub async fn is_in_audit_log(
		&self,
		guild: Id<GuildMarker>,
		user: Id<UserMarker>,
		kind: AuditLogEventType,
		since: OffsetDateTime,
		mut is_wanted: impl FnMut(&Entry) -> bool,
	) -> Result<Option<bool>, ModerationError> {
		if !self.has_permission(guild, Permissions::VIEW_AUDIT_LOG) {
			return Ok(None);
		}
		let target = user.to_string();
		let mut before = None;
		for _ in 0..PAGES {
			let mut request = self.http.audit_log(guild).action_type(kind).limit(100);
			if let Some(before) = before {
				request = request.before(before);
			}
			let page = match request.await {
				Ok(response) => response.bytes().await?,
				Err(error) => match ModerationError::from(error) {
					ModerationError::Forbidden => return Ok(None),
					error => return Err(error),
				},
			};
			let Ok(Page { audit_log_entries: mut entries, users }) = serde_json::from_slice(&page) else {
				tracing::warn!(%guild, "could not read the audit log");
				return Ok(None);
			};
			for entry in &mut entries {
				entry.is_by_bot = users.iter().any(|user| user.bot && Some(user.id) == entry.user_id);
			}
			// The newest come first.
			let mut new = entries.iter().take_while(|entry| created_at(entry.id) >= since);
			if new.any(|entry| entry.target_id.as_deref() == Some(&*target) && is_wanted(entry)) {
				return Ok(Some(true));
			}
			match entries.last() {
				Some(last) if entries.len() == 100 && created_at(last.id) >= since => before = Some(last.id.get()),
				_ => return Ok((OffsetDateTime::now_utc() - since < KEPT).then_some(false)),
			}
		}
		Ok(None)
	}
}

/// When something happened.
pub fn created_at(id: impl Snowflake) -> OffsetDateTime {
	let nanoseconds = i128::from(id.timestamp()) * 1_000_000;
	OffsetDateTime::from_unix_timestamp_nanos(nanoseconds).expect("Discord's times are valid")
}
