use std::{
	fmt::{self, Display, Formatter},
	ops::RangeInclusive,
};

use serde_json::Value;
use twilight_model::id::marker::GenericMarker;

use super::KEYS;
use crate::ids;

/// What a setting holds. For a list, what each entry holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
	Boolean,
	/// Milliseconds.
	Duration {
		maximum: i64,
	},
	Emoji,
	Guild,
	/// The number of a punishment by automod.
	HardAction,
	Hostname,
	Integer {
		minimum: i64,
		maximum: i64,
	},
	InviteCode,
	Language,
	Role,
	/// What automod does about a message, one bit for each.
	SoftAction,
	/// Has its own commands, and is not set through a key.
	Structured,
	TextChannel,
	VoiceChannel,
	Word,
}

impl Kind {
	/// The longest text the column holds.
	fn maximum_length(self) -> Option<usize> {
		match self {
			Self::Emoji | Self::Hostname => Some(128),
			Self::Word => Some(32),
			_ => None,
		}
	}
}

/// How many entries a list may have, which is how many channels a server can
/// have. Each message is compared with some of these lists.
const MAXIMUM_ENTRIES: usize = 500;

#[derive(Debug)]
pub struct Key {
	pub(super) index: usize,
	/// The column, and the name `/conf` and error messages use.
	pub name: &'static str,
	/// The name in the API.
	pub property: String,
	pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
	/// The guild does not have it.
	Missing {
		value: String,
	},
	/// Skyra would give a role that the user or she may not give.
	Role {
		name: String,
		refusal: RoleRefusal,
	},
	Entries {
		count: usize,
		maximum: usize,
	},
	Length {
		value: String,
		maximum: usize,
	},
	Range {
		value: i64,
		minimum: i64,
		maximum: i64,
	},
	/// A word has a range such as `[z-a]` or `[😀-😁]`.
	WordRange {
		value: String,
	},
	Structured,
	/// Milliseconds.
	TimeoutDuration {
		value: Option<i64>,
	},
	Type {
		value: Value,
	},
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RoleRefusal {
	AboveSkyra,
	AboveUser,
	/// Another restriction or the mute has it.
	InUse,
	/// The user cannot give any role.
	ManageRoles,
	/// Everyone has it, or an integration gives it.
	NotAssignable,
}

impl Problem {
	/// The durations to choose from for a timeout by automod: at most what
	/// Discord allows.
	pub(super) const TIMEOUT: RangeInclusive<i64> = 5000..=28 * 86_400_000;
}

/// Displays as `<key>: <reason>`, which the dashboard relies on.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{}: {problem}", key.property)]
pub struct InvalidValue {
	pub key: &'static Key,
	pub problem: Problem,
}

impl Display for Problem {
	fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
		match self {
			Self::Entries { count, maximum } => write!(f, "{count} entries are more than {maximum}"),
			Self::Length { value, maximum } => write!(f, "{value} is longer than {maximum} characters"),
			Self::Missing { value } => write!(f, "{value} does not exist in the server"),
			Self::Role { name, refusal } => match refusal {
				RoleRefusal::AboveSkyra => write!(f, "@{name} is not below Skyra's highest role"),
				RoleRefusal::AboveUser => write!(f, "@{name} is not below your highest role"),
				RoleRefusal::InUse => write!(f, "@{name} is already the role of another restriction or the mute"),
				RoleRefusal::ManageRoles => write!(f, "you need the Manage Roles permission to choose @{name}"),
				RoleRefusal::NotAssignable => write!(f, "nobody can give @{name} to a member"),
			},
			Self::Range { value, minimum, maximum } => write!(f, "{value} is not between {minimum} and {maximum}"),
			Self::WordRange { value } => {
				write!(f, "{value} has a range that does not go from a lower to a higher letter")
			}
			Self::Structured => f.write_str("this setting cannot be changed here"),
			Self::TimeoutDuration { value } => {
				let value = value.map_or_else(|| "null".to_owned(), |value| value.to_string());
				let (minimum, maximum) = Self::TIMEOUT.into_inner();
				write!(f, "{value} is not between {minimum} and {maximum}, and a mute or timeout needs a duration")
			}
			Self::Type { value } => write!(f, "{value} is not a valid value"),
		}
	}
}

impl Key {
	pub fn by_name(name: &str) -> Option<&'static Self> {
		KEYS.iter().find(|key| key.name == name)
	}

	pub fn by_property(property: &str) -> Option<&'static Self> {
		KEYS.iter().find(|key| key.property == property)
	}

	/// Checks how long a new list is. An older one may be longer, but not grow.
	pub fn check_count(&self, value: &Value, current: &Value) -> Result<(), Problem> {
		let count = |value: &Value| value.as_array().map_or(0, Vec::len);
		if count(value) <= MAXIMUM_ENTRIES.max(count(current)) {
			return Ok(());
		}
		Err(Problem::Entries { count: count(value), maximum: MAXIMUM_ENTRIES })
	}

	/// Checks what does not depend on the guild. Whether a channel or a role
	/// exists is up to the caller, which has the store.
	pub(super) fn check(&self, value: &Value) -> Result<(), Problem> {
		if self.kind == Kind::Structured {
			return Err(Problem::Structured);
		}
		match value {
			Value::Array(entries) => entries.iter().try_for_each(|entry| self.check_entry(entry)),
			value => self.check_entry(value),
		}
	}

	fn check_entry(&self, value: &Value) -> Result<(), Problem> {
		let range = |minimum, maximum| match value.as_i64() {
			Some(value) if (minimum..=maximum).contains(&value) => Ok(()),
			Some(value) => Err(Problem::Range { value, minimum, maximum }),
			None => Err(Problem::Type { value: value.clone() }),
		};
		let is_valid = match self.kind {
			_ if value.is_null() => true,
			Kind::Duration { maximum } => return range(0, maximum),
			Kind::HardAction => return range(0, 6),
			Kind::SoftAction => return range(0, 7),
			Kind::Integer { minimum, maximum } => return range(minimum, maximum),
			Kind::Boolean => value.is_boolean(),
			Kind::Guild | Kind::Role | Kind::TextChannel | Kind::VoiceChannel => {
				value.as_str().is_some_and(|id| ids::parse::<GenericMarker>(id).is_some())
			}
			Kind::Emoji | Kind::Hostname | Kind::InviteCode | Kind::Language | Kind::Word => value.is_string(),
			Kind::Structured => false,
		};
		if !is_valid {
			return Err(Problem::Type { value: value.clone() });
		}
		value.as_str().map_or(Ok(()), |text| self.check_length(text))
	}

	pub fn check_length(&self, text: &str) -> Result<(), Problem> {
		match self.kind.maximum_length() {
			Some(maximum) if text.chars().count() > maximum => Err(Problem::Length { value: text.to_owned(), maximum }),
			_ => Ok(()),
		}
	}
}

/// `selfmod_links_enabled` to `selfmodLinksEnabled`.
pub(super) fn camel_case(field: &str) -> String {
	let mut words = field.split('_');
	let first = words.next().unwrap_or_default().to_owned();
	words.fold(first, |mut property, word| {
		let (initial, rest) = word.split_at(1);
		property.push_str(&initial.to_ascii_uppercase());
		property.push_str(rest);
		property
	})
}
