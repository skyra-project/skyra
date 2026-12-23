//! Changes that a user makes to a guild's settings, from the website or with a
//! command. What a value has to look like without knowing the guild is checked
//! by [`Key`].

use std::{
	collections::HashSet,
	sync::{Arc, LazyLock},
};

use aether_automod::{WordProblem, check_word};
use aether_db::{
	GuildSettings,
	settings::{Edit, InvalidValue, Key, Kind, Problem, RoleRefusal},
};
use aether_store::{Guild, Role};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use regex::Regex;
use reqwest::Url;
use serde_json::Value;
use twilight_model::{
	channel::ChannelType,
	guild::Permissions,
	id::{
		Id,
		marker::{GuildMarker, RoleMarker, UserMarker},
	},
};

use crate::bot::Bot;

/// The languages that have files in `src/languages`.
pub const LANGUAGES: [&str; 32] = [
	"bg", "cs", "da", "de", "el", "en-GB", "en-US", "es-419", "es-ES", "fi", "fr", "hi", "hr", "hu", "id", "it", "ja",
	"ko", "lt", "nl", "no", "pl", "pt-BR", "ro", "ru", "sv-SE", "th", "tr", "uk", "vi", "zh-CN", "zh-TW",
];

/// The settings whose roles Skyra gives to members. Without a check, someone
/// could get a role from her that they may not give themselves.
const GIVEN_ROLES: [&str; 10] = [
	"rolesInitial",
	"rolesInitialBots",
	"rolesInitialHumans",
	"rolesMuted",
	"rolesPublic",
	"rolesRestrictedAttachment",
	"rolesRestrictedEmbed",
	"rolesRestrictedEmoji",
	"rolesRestrictedReaction",
	"rolesRestrictedVoice",
];

/// The settings that cannot share a role, as a member with one of the actions
/// would get the other too, and nobody could tell which of them to lift.
const ACTION_ROLES: [&str; 6] = [
	"rolesMuted",
	"rolesRestrictedAttachment",
	"rolesRestrictedEmbed",
	"rolesRestrictedEmoji",
	"rolesRestrictedReaction",
	"rolesRestrictedVoice",
];

/// What JavaScript's `encodeURIComponent` leaves alone, as the settings have it.
const EMOJI: &AsciiSet = &NON_ALPHANUMERIC
	.remove(b'-')
	.remove(b'_')
	.remove(b'.')
	.remove(b'!')
	.remove(b'~')
	.remove(b'*')
	.remove(b'\'')
	.remove(b'(')
	.remove(b')');

/// Who changes the settings.
#[derive(Clone, Copy)]
pub struct Editor<'a> {
	pub user: Id<UserMarker>,
	pub roles: &'a [Id<RoleMarker>],
}

#[derive(Debug, thiserror::Error)]
pub enum ChangeError {
	#[error("the values are not valid")]
	Invalid(Vec<InvalidValue>),
	#[error("the guild is not known")]
	UnknownGuild,
	#[error(transparent)]
	Database(#[from] aether_db::Error),
}

impl Bot {
	/// Checks every change, then saves all of them or none.
	pub async fn change_settings(
		&self,
		id: Id<GuildMarker>,
		mut edit: Edit<'_>,
		editor: Editor<'_>,
		changes: Vec<(&'static Key, Value)>,
	) -> Result<Arc<GuildSettings>, ChangeError> {
		let current = json(&edit);
		let too_long = changes.iter().filter_map(|(key, value)| {
			let problem = key.check_count(value, &current[&key.property]).err()?;
			Some(InvalidValue { key, problem })
		});
		let too_long = too_long.collect::<Vec<_>>();
		if !too_long.is_empty() {
			return Err(ChangeError::Invalid(too_long));
		}
		// A long list takes a while, and events wait for the store.
		let words = changes.iter().filter(|(key, _)| key.kind == Kind::Word);
		let wrong_words =
			words.filter_map(|(key, value)| check(key, &current[&key.property], value, check_word_entry).err());
		let wrong_words = wrong_words.collect::<Vec<_>>();
		let check = |guild: &Guild| {
			let changes = changes.iter();
			let changes = changes.filter(|(key, _)| key.kind != Kind::Word);
			let check = |(key, value): &(&'static Key, Value)| {
				check(key, &current[&key.property], value, |text| check_entry(guild, editor, key, text)).err()
			};
			changes.filter_map(check).collect()
		};
		let mut errors: Vec<InvalidValue> = self.store.read(id, check).ok_or(ChangeError::UnknownGuild)?;
		errors.extend(wrong_words);
		let action_roles = changes.iter().map(|(key, _)| *key).filter(|key| ACTION_ROLES.contains(&&*key.property));
		let action_roles = action_roles.collect::<Vec<_>>();
		errors.extend(edit.change(changes).err().into_iter().flatten());
		errors.extend(
			self.store.read(id, |guild| find_shared(guild, &action_roles, &current, &json(&edit))).unwrap_or_default(),
		);
		if errors.is_empty() { Ok(edit.save().await?) } else { Err(ChangeError::Invalid(errors)) }
	}
}

/// The settings by their name in the API.
pub fn json(settings: &GuildSettings) -> Value {
	serde_json::to_value(settings).expect("settings are JSON")
}

/// An emoji of Unicode, as the settings have it.
pub fn encode_emoji(emoji: &str) -> String {
	utf8_percent_encode(emoji, EMOJI).to_string()
}

/// Whether two emojis of the settings are the same to Discord, which does not
/// always keep the variation selector.
pub fn is_same_emoji(left: &str, right: &str) -> bool {
	let is_custom = |emoji: &str| !emoji.contains('%');
	if is_custom(left) || is_custom(right) {
		return is_custom(left) && is_custom(right) && left.get(1..) == right.get(1..);
	}
	let bare = |emoji: &str| emoji.replace("%EF%B8%8F", "");
	bare(left) == bare(right)
}

pub fn is_channel_of(kind: Kind, channel: ChannelType) -> bool {
	match kind {
		Kind::TextChannel => matches!(channel, ChannelType::GuildText | ChannelType::GuildAnnouncement),
		Kind::VoiceChannel => matches!(channel, ChannelType::GuildVoice | ChannelType::GuildStageVoice),
		_ => false,
	}
}

/// Checks the entries that the setting does not have yet. Those it has may be
/// about a channel or role that was deleted, and must not block other changes.
/// A value of the wrong type, or one that is too long, is left to [`Key`].
fn check(
	key: &'static Key,
	current: &Value,
	value: &Value,
	check: impl Fn(&str) -> Result<(), Problem>,
) -> Result<(), InvalidValue> {
	let (entries, known) = match (value, current) {
		(Value::Array(entries), Value::Array(known)) => (&**entries, &**known),
		(value, current) => (std::slice::from_ref(value), std::slice::from_ref(current)),
	};
	let known = known.iter().collect::<HashSet<_>>();
	let mut added = entries.iter().filter(|entry| !known.contains(entry));
	added
		.try_for_each(|entry| entry.as_str().filter(|text| key.check_length(text).is_ok()).map_or(Ok(()), &check))
		.map_err(|problem| InvalidValue { key, problem })
}

/// Finds the roles that a change gave to several actions. The ones that shared
/// a role before still do.
fn find_shared(guild: &Guild, changed: &[&'static Key], current: &Value, new: &Value) -> Vec<InvalidValue> {
	let shared = changed.iter().filter_map(|key| {
		let property = &*key.property;
		let role = new[property].as_str().filter(|_| new[property] != current[property])?;
		if !ACTION_ROLES.iter().any(|other| *other != property && new[other].as_str() == Some(role)) {
			return None;
		}
		let name = role.parse().ok().and_then(|id| guild.roles.get(&id)).map_or(role, |role| &role.name).to_owned();
		Some(InvalidValue { key, problem: Problem::Role { name, refusal: RoleRefusal::InUse } })
	});
	shared.collect()
}

fn check_word_entry(text: &str) -> Result<(), Problem> {
	match check_word(text) {
		Ok(()) if text == text.trim().to_lowercase() => Ok(()),
		Err(WordProblem::Range) => Err(Problem::WordRange { value: text.to_owned() }),
		_ => Err(Problem::Type { value: text.into() }),
	}
}

fn check_entry(guild: &Guild, editor: Editor<'_>, key: &'static Key, text: &str) -> Result<(), Problem> {
	let missing = || Problem::Missing { value: text.to_owned() };
	let is_valid = match key.kind {
		Kind::TextChannel | Kind::VoiceChannel => {
			let channel = text.parse().ok().and_then(|id| guild.channels.get(&id)).ok_or_else(missing)?;
			is_channel_of(key.kind, channel.kind)
		}
		Kind::Role => {
			let id = text.parse().map_err(|_| missing())?;
			let role = guild.roles.get(&id).ok_or_else(missing)?;
			// Nobody has the role of everyone in their list, so no setting works with it.
			let is_checked = GIVEN_ROLES.contains(&&*key.property) || id.cast() == guild.id;
			let refusal = refuse_role(guild, editor, id, role).filter(|_| is_checked);
			return refusal.map_or(Ok(()), |refusal| Err(Problem::Role { name: role.name.to_string(), refusal }));
		}
		Kind::Language => LANGUAGES.contains(&text),
		Kind::Hostname => is_hostname(text),
		Kind::InviteCode => {
			(2..=100).contains(&text.len())
				&& text.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
		}
		Kind::Emoji => is_emoji(text),
		_ => true,
	};
	if is_valid { Ok(()) } else { Err(Problem::Type { value: text.into() }) }
}

/// Why a user cannot make Skyra give a role.
pub fn refuse_role(guild: &Guild, editor: Editor<'_>, id: Id<RoleMarker>, role: &Role) -> Option<RoleRefusal> {
	if role.managed || id.cast() == guild.id {
		return Some(RoleRefusal::NotAssignable);
	}
	if !guild.permissions(editor.user, editor.roles).contains(Permissions::MANAGE_ROLES) {
		return Some(RoleRefusal::ManageRoles);
	}
	if guild.me.as_ref().is_some_and(|me| !guild.outranks(&me.roles, &[id])) {
		return Some(RoleRefusal::AboveSkyra);
	}
	(guild.meta.owner_id != editor.user && !guild.outranks(editor.roles, &[id])).then_some(RoleRefusal::AboveUser)
}

/// Whether it is a domain as a browser would write it, or one after `*.`.
fn is_hostname(text: &str) -> bool {
	let domain = text.strip_prefix("*.").unwrap_or(text);
	let url = Url::parse(&format!("https://{domain}"));
	url.is_ok_and(|url| url.host_str() == Some(domain)) && domain.contains('.') && !domain.contains('*')
}

pub fn is_emoji(text: &str) -> bool {
	static CUSTOM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[as]\d{17,20}$").expect("it is valid"));
	static UNICODE: LazyLock<Regex> = LazyLock::new(|| {
		let one = r"\p{Extended_Pictographic}[\x{FE0F}\p{Emoji_Modifier}]*";
		let tags = r"[\x{E0020}-\x{E007F}]*";
		let flag = r"\p{Regional_Indicator}{2}";
		let keycap = r"[0-9#*]\x{FE0F}?\x{20E3}";
		Regex::new(&format!(r"^(?:{one}(?:\x{{200D}}{one})*{tags}|{flag}|{keycap})$")).expect("it is valid")
	});

	CUSTOM.is_match(text)
		|| percent_decode_str(text)
			.decode_utf8()
			.is_ok_and(|emoji| UNICODE.is_match(&emoji) && encode_emoji(&emoji) == text)
}

#[test]
fn values() {
	for (text, expected) in [
		("s254360814063058944", true),
		("%F0%9F%91%8D", true),
		("%f0%9f%91%8d", false),
		("%E2%9D%A4%EF%B8%8F", true),
		("1%EF%B8%8F%E2%83%A3", true),
		("%F0%9F%87%AA%F0%9F%87%B8", true),
		("%F0%9F%91%A9%F0%9F%8F%BD%E2%80%8D%F0%9F%92%BB", true),
		("👍", false),
		("1", false),
		("a", false),
		("%FF", false),
	] {
		assert_eq!(is_emoji(text), expected, "{text}");
	}
	for (text, expected) in [
		("example.com", true),
		("*.example.com", true),
		("xn--bcher-kva.example", true),
		("bücher.example", false),
		("Example.com", false),
		("example.com/path", false),
		("example.com:80", false),
		("me@example.com", false),
		("*.*.com", false),
		("com", false),
		("", false),
	] {
		assert_eq!(is_hostname(text), expected, "{text}");
	}
}
