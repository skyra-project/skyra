use aether_db::{Case, CaseFlags, CaseKind};
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime};
use twilight_model::{
	channel::message::Component,
	id::{Id, marker::UserMarker},
};

use super::{Card, Media, Tone, at, duration, escape, moderator, person, quoted, shorten};

/// The longest reason that Discord takes for its audit log.
const MAXIMUM_REASON: usize = 512;

/// How every reason of an action begins in Discord's audit log.
const AUDIT_PREFIX: &str = "[Action] ";
/// What the TypeScript bot writes in its languages. Those without a translation
/// have it in English.
const AUDIT_PREFIXES: [&str; 2] = [AUDIT_PREFIX, "[Acción] "];

/// In Discord's audit log, for a role given to someone who came back.
pub const CAME_BACK: &str = "Came back, and gets this role again";

/// Who did something without Skyra.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum By {
	User(Id<UserMarker>),
	/// Discord's AutoMod.
	AutoMod,
	/// Skyra may not view the audit log.
	Unknown,
}

impl By {
	const KEY: &str = "by";

	/// What the case has to remember. The user is its moderator.
	pub fn to_json(self) -> Option<Value> {
		match self {
			Self::User(_) => None,
			Self::AutoMod => Some(json!({ Self::KEY: "automod" })),
			Self::Unknown => Some(json!({ Self::KEY: "unknown" })),
		}
	}
}

/// Who is behind a case.
pub fn author(case: &Case) -> String {
	match case.extra_data.as_ref().and_then(|data| data.get(By::KEY)?.as_str()) {
		Some("automod") => "Discord's AutoMod".to_owned(),
		Some(_) => "someone else (I can't view the audit log)".to_owned(),
		None => moderator(case.moderator_id),
	}
}

/// The reason of a case for what Discord's AutoMod did.
pub fn rule(name: &str) -> String {
	format!("Rule: {name}")
}

/// The message about a case in the moderation log. `image` is the name of the
/// attached one.
pub fn log(case: &Case, user: &str, image: Option<&str>) -> Vec<Component> {
	Card { media: image.map(Media::attached).into_iter().collect(), ..describe(case, user) }.build()
}

/// The name of an uploaded image.
pub fn filename(url: &str) -> Option<&str> {
	let path = url.split('?').next()?;
	path.rsplit('/').next().filter(|name| name.starts_with("evidence."))
}

/// A case for whoever asks for it.
pub fn view(case: &Case, user: &str) -> Vec<Component> {
	let mut card = describe(case, user);
	if case.flags.contains(CaseFlags::ARCHIVED) {
		card.facts.push("Archived".to_owned());
	} else if case.flags.contains(CaseFlags::COMPLETED) {
		card.facts.push("No longer active".to_owned());
	}
	if let Some(length) = case.duration {
		card.facts.push(format!("Duration: {}", duration(length)));
	}
	let log = case
		.log
		.map(|(channel, message)| format!("https://discord.com/channels/{}/{channel}/{message}", case.guild_id));
	match (&log, &case.image_url) {
		(Some(log), Some(_)) => card.facts.push(format!("Image: [in the moderation log]({log})")),
		(None, Some(url)) => card.facts.push(format!("Image: [open it]({url})")),
		(Some(log), None) => card.footer = format!("{} · [Log]({log})", card.footer),
		(None, None) => {}
	}
	card.build()
}

/// When the action ends or ended by itself. `None` when it was lifted earlier.
pub fn ending(case: &Case) -> Option<String> {
	let end = case.expires_at()?;
	if case.is_open() {
		Some(format!("ends {}", at(end, 'R')))
	} else {
		(end <= OffsetDateTime::now_utc()).then(|| format!("ended {}", at(end, 'R')))
	}
}

fn describe(case: &Case, user: &str) -> Card {
	let lift = case.flags.contains(CaseFlags::UNDO);
	let kind = case.kind.map_or("Unknown action", |kind| title(kind, lift, case.duration.is_some()));
	let mut headline = format!("**{kind}**");
	if let Some(id) = case.user_id {
		headline = format!("{headline} · {}", person(user, id));
	}
	if let Some(end) = ending(case) {
		headline = format!("{headline} · {end}");
	}

	let extra = |key| case.extra_data.as_ref()?.get(key)?.as_str();
	let mut facts = Vec::new();
	if let Some(role) = extra("role").filter(|_| matches!(case.kind, Some(CaseKind::RoleAdd | CaseKind::RoleRemove))) {
		facts.push(format!("Role: <@&{role}>"));
	}
	if let Some(name) = extra("oldName").filter(|_| !lift) {
		facts.push(format!("Nickname before: {}", escape(name)));
	}

	let created_at = case.created_at.unwrap_or_else(OffsetDateTime::now_utc);
	Card {
		facts,
		quote: case.reason.clone(),
		footer: format!("Case {} · by {} · {}", case.id, author(case), at(created_at, 'f')),
		..Card::new(case.kind.map_or(Tone::Amber, |kind| tone(kind, lift)), headline)
	}
}

/// What a user is told about an action on them.
#[derive(Clone, Copy, Debug)]
pub struct Notice<'a> {
	pub guild: &'a str,
	pub kind: CaseKind,
	pub lift: bool,
	pub duration: Option<Duration>,
	pub reason: Option<&'a str>,
	/// `None` when the moderator stays anonymous.
	pub moderator: Option<Id<UserMarker>>,
}

pub fn notice(notice: Notice) -> String {
	let guild = format!("**{}**", escape(notice.guild));
	let mut text = match (notice.kind, notice.lift) {
		(CaseKind::Ban, false) => format!("You were banned from {guild}"),
		(CaseKind::Ban, true) => format!("You were unbanned from {guild}"),
		(CaseKind::Kick, _) => format!("You were kicked from {guild}"),
		(CaseKind::Softban, _) => {
			format!("You were kicked from {guild} and your latest messages were deleted")
		}
		(CaseKind::Mute, false) => format!("You were muted in {guild}"),
		(CaseKind::Mute, true) => format!("You were unmuted in {guild}"),
		(CaseKind::Timeout, false) => format!("You were timed out in {guild}"),
		(CaseKind::Timeout, true) => format!("Your timeout in {guild} was lifted"),
		(CaseKind::Warning, false) => format!("You were warned in {guild}"),
		(CaseKind::Warning, true) => format!("A warning you had in {guild} was lifted"),
		(CaseKind::VoiceKick, _) => format!("You were disconnected from voice in {guild}"),
		(CaseKind::VoiceMute, false) => format!("You were muted in the voice channels of {guild}"),
		(CaseKind::VoiceMute, true) => format!("You were unmuted in the voice channels of {guild}"),
		(CaseKind::SetNickname, false) => format!("Your nickname in {guild} was changed"),
		(CaseKind::SetNickname, true) => format!("Your nickname in {guild} was restored"),
		(CaseKind::RoleAdd, false) | (CaseKind::RoleRemove, true) => format!("You were given a role in {guild}"),
		(CaseKind::RoleRemove, false) | (CaseKind::RoleAdd, true) => format!("A role was taken from you in {guild}"),
		// Nobody is told about a note, and Discord refuses an empty message.
		(CaseKind::Note, _) => return String::new(),
		(CaseKind::RestrictedReaction, lift) => restriction(lift, "reactions", &guild),
		(CaseKind::RestrictedEmbed, lift) => restriction(lift, "embeds", &guild),
		(CaseKind::RestrictedAttachment, lift) => restriction(lift, "attachments", &guild),
		(CaseKind::RestrictedVoice, lift) => restriction(lift, "voice channels", &guild),
		(CaseKind::RestrictedEmoji, lift) => restriction(lift, "external emojis", &guild),
	};
	if let Some(length) = notice.duration {
		text = format!("{text} for {}", duration(length));
	}
	text.push('.');
	if let Some(id) = notice.moderator {
		text = format!("{text}\nModerator: {}", moderator(id));
	}
	if let Some(reason) = notice.reason {
		text = format!("{text}\n{}", quoted(&shorten(reason, 1500)));
	}
	shorten(&format!("{text}\n-# You can turn these messages off with `/moderation-dm`."), 2000)
}

/// The reason in Discord's audit log.
pub fn audit_reason(kind: CaseKind, lift: bool, reason: Option<&str>) -> String {
	let action = format!("{AUDIT_PREFIX}{}", title(kind, lift, false));
	match reason {
		// A header cannot have line breaks.
		Some(reason) => shorten(&format!("{action} | Reason: {reason}").replace(['\r', '\n'], " "), MAXIMUM_REASON),
		None => action,
	}
}

/// Whether Skyra wrote a reason of Discord's audit log for an action.
pub fn is_audit_reason(reason: &str) -> bool {
	AUDIT_PREFIXES.iter().any(|prefix| reason.starts_with(prefix))
}

/// The reason of the case that ends a timed one.
pub fn expired(length: Duration) -> String {
	format!("Ended after {}", duration(length))
}

fn restriction(lift: bool, what: &str, guild: &str) -> String {
	if lift {
		format!("You can use {what} in {guild} again")
	} else {
		format!("You can no longer use {what} in {guild}")
	}
}

pub fn title(kind: CaseKind, lift: bool, temporary: bool) -> &'static str {
	match (kind, lift) {
		(CaseKind::Ban, false) if temporary => "Temporary ban",
		(CaseKind::Ban, false) => "Ban",
		(CaseKind::Ban, true) => "Unban",
		(CaseKind::Kick, _) => "Kick",
		(CaseKind::Softban, _) => "Softban",
		(CaseKind::Mute, false) => "Mute",
		(CaseKind::Mute, true) => "Unmute",
		(CaseKind::Timeout, false) => "Timeout",
		(CaseKind::Timeout, true) => "Timeout lifted",
		(CaseKind::Warning, false) => "Warning",
		(CaseKind::Warning, true) => "Warning lifted",
		(CaseKind::Note, _) => "Note",
		(CaseKind::VoiceKick, _) => "Voice kick",
		(CaseKind::VoiceMute, false) => "Voice mute",
		(CaseKind::VoiceMute, true) => "Voice unmute",
		(CaseKind::SetNickname, false) => "Nickname set",
		(CaseKind::SetNickname, true) => "Nickname restored",
		(CaseKind::RoleAdd, false) => "Role added",
		(CaseKind::RoleAdd, true) => "Added role removed",
		(CaseKind::RoleRemove, false) => "Role removed",
		(CaseKind::RoleRemove, true) => "Removed role given back",
		(CaseKind::RestrictedReaction, false) => "Reaction restriction",
		(CaseKind::RestrictedReaction, true) => "Reaction restriction lifted",
		(CaseKind::RestrictedEmbed, false) => "Embed restriction",
		(CaseKind::RestrictedEmbed, true) => "Embed restriction lifted",
		(CaseKind::RestrictedAttachment, false) => "Attachment restriction",
		(CaseKind::RestrictedAttachment, true) => "Attachment restriction lifted",
		(CaseKind::RestrictedVoice, false) => "Voice restriction",
		(CaseKind::RestrictedVoice, true) => "Voice restriction lifted",
		(CaseKind::RestrictedEmoji, false) => "Emoji restriction",
		(CaseKind::RestrictedEmoji, true) => "Emoji restriction lifted",
	}
}

fn tone(kind: CaseKind, lift: bool) -> Tone {
	match kind {
		CaseKind::RoleAdd => {
			if lift {
				Tone::Red
			} else {
				Tone::Green
			}
		}
		_ if lift => Tone::Green,
		CaseKind::Warning | CaseKind::SetNickname => Tone::Amber,
		CaseKind::Note => Tone::Blue,
		_ => Tone::Red,
	}
}
