use std::{collections::HashSet, hash::Hash, ops::Deref};

use compact_str::CompactString;
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::Value;
use sqlx::{Postgres, QueryBuilder, Row, postgres::PgRow, types::Json};
use twilight_model::id::{
	Id,
	marker::{ChannelMarker, MessageMarker, RoleMarker, UserMarker},
};

use crate::{Result, ids};

/// A type that a settings column can have.
pub(super) trait Field: Sized {
	fn read(row: &PgRow, column: &str) -> Result<Self>;
	fn bind(&self, query: &mut QueryBuilder<Postgres>);
}

/// The entries of a list setting, in the order they were added and without
/// duplicates. Lists saved with duplicates lose them when read.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(transparent)]
pub struct List<T>(Box<[T]>);

impl<T> Default for List<T> {
	fn default() -> Self {
		Self(Box::default())
	}
}

impl<T> Deref for List<T> {
	type Target = [T];

	fn deref(&self) -> &[T] {
		&self.0
	}
}

impl<T: Eq + Hash> FromIterator<T> for List<T> {
	fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
		let mut list = iter.into_iter().collect::<Vec<_>>();
		let mut seen = HashSet::with_capacity(list.len());
		let is_new = list.iter().map(|item| seen.insert(item)).collect::<Vec<_>>();
		let mut is_new = is_new.into_iter();
		list.retain(|_| is_new.next() == Some(true));
		Self(list.into())
	}
}

impl<T: Clone + PartialEq> List<T> {
	/// Returns `false` when the list already has it.
	pub fn add(&mut self, item: T) -> bool {
		if self.0.contains(&item) {
			return false;
		}
		let mut list = std::mem::take(&mut self.0).into_vec();
		list.push(item);
		self.0 = list.into();
		true
	}

	/// Returns whether anything was removed.
	pub fn retain(&mut self, keep: impl FnMut(&T) -> bool) -> bool {
		let before = self.0.len();
		let mut list = std::mem::take(&mut self.0).into_vec();
		list.retain(keep);
		self.0 = list.into();
		self.0.len() != before
	}
}

impl<'de, T: Deserialize<'de> + Eq + Hash> Deserialize<'de> for List<T> {
	fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		Vec::deserialize(deserializer).map(Self::from_iter)
	}
}

/// Roles given back to a member who joins again.
#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct StickyRoles {
	pub user: Id<UserMarker>,
	pub roles: List<Id<RoleMarker>>,
	/// Roles that the member may still have, although a restriction has another
	/// one now.
	#[serde(default, skip_serializing_if = "<[_]>::is_empty")]
	pub replaced: List<ReplacedRole>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct ReplacedRole {
	pub from: Id<RoleMarker>,
	pub to: Id<RoleMarker>,
}

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct ReactionRole {
	pub channel: Id<ChannelMarker>,
	/// `s<id>`, `a<id>` or a percent-encoded character.
	pub emoji: Box<str>,
	/// `None` when it applies to every message of the channel.
	pub message: Option<Id<MessageMarker>>,
	pub role: Id<RoleMarker>,
}

/// A member can hold one role of a set at a time.
#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct UniqueRoleSet {
	pub name: Box<str>,
	pub roles: List<Id<RoleMarker>>,
}

macro_rules! plain_fields {
	($($type:ty),*) => {
		$(impl Field for $type {
			fn read(row: &PgRow, column: &str) -> Result<Self> {
				row.try_get(column)
			}

			fn bind(&self, query: &mut QueryBuilder<Postgres>) {
				query.push_bind(*self);
			}
		})*
	};
}

plain_fields!(bool, i16, i32, Option<i64>);

impl Field for CompactString {
	fn read(row: &PgRow, column: &str) -> Result<Self> {
		row.try_get::<&str, _>(column).map(Into::into)
	}

	fn bind(&self, query: &mut QueryBuilder<Postgres>) {
		query.push_bind(self.to_string());
	}
}

impl<T> Field for Option<Id<T>> {
	fn read(row: &PgRow, column: &str) -> Result<Self> {
		row.try_get::<Option<&str>, _>(column).map(|id| id.and_then(ids::parse))
	}

	fn bind(&self, query: &mut QueryBuilder<Postgres>) {
		query.push_bind(self.map(ids::text));
	}
}

// The array columns are nullable, although nothing writes a null to them.
impl<T> Field for List<Id<T>> {
	fn read(row: &PgRow, column: &str) -> Result<Self> {
		let ids = row.try_get::<Option<Vec<String>>, _>(column)?.unwrap_or_default();
		Ok(ids.iter().filter_map(|id| ids::parse(id)).collect())
	}

	fn bind(&self, query: &mut QueryBuilder<Postgres>) {
		query.push_bind(self.iter().map(|id| ids::text(*id)).collect::<Vec<_>>());
	}
}

impl Field for List<Box<str>> {
	fn read(row: &PgRow, column: &str) -> Result<Self> {
		let entries = row.try_get::<Option<Vec<String>>, _>(column)?.unwrap_or_default();
		Ok(entries.into_iter().map(Into::into).collect())
	}

	fn bind(&self, query: &mut QueryBuilder<Postgres>) {
		query.push_bind(self.iter().map(ToString::to_string).collect::<Vec<_>>());
	}
}

/// The lists that features rewrite whole.
trait Structured: Clone + DeserializeOwned + Eq + Hash + Serialize + Send + Sync + Unpin + 'static {}

impl Structured for StickyRoles {}
impl Structured for ReactionRole {}
impl Structured for UniqueRoleSet {}

impl<T: Structured> Field for List<T> {
	fn read(row: &PgRow, column: &str) -> Result<Self> {
		// Old rows have entries that no version of the bot can use, such as reaction
		// roles without a role.
		let entries = row.try_get::<Json<Vec<Value>>, _>(column)?.0;
		Ok(entries.into_iter().filter_map(|entry| serde_json::from_value(entry).ok()).collect())
	}

	fn bind(&self, query: &mut QueryBuilder<Postgres>) {
		query.push_bind(Json(self.clone()));
	}
}
