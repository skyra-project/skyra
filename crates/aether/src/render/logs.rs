//! The messages in the logs, except those about cases.

use std::fmt::{Debug, Display};

use aether_db::CaseKind;
use aether_store::{Attachment, Channel, Emoji, GuildMeta, Message, Role};
use similar::{ChangeTag, TextDiff};
use time::{Duration, OffsetDateTime};
use twilight_model::{
	channel::{
		ChannelType,
		permission_overwrite::{PermissionOverwrite, PermissionOverwriteType},
	},
	guild::{GuildFeature, MfaLevel, Permissions, SystemChannelFlags},
	id::{
		Id,
		marker::{ChannelMarker, GuildMarker, MessageMarker, RoleMarker, UserMarker},
	},
	util::ImageHash,
};

use super::{
	Card, Media, Tone, at, duration, escape, length, moderator, permissions, person, roles::roles as mentions, shorten,
	split_at,
};

/// How much of a text to show when it changed.
const MAXIMUM_VALUE: usize = 300;
/// Instead of the messages of an age-restricted channel.
pub const AGE_RESTRICTED: &str = "The channel is age-restricted. I only show what was in it in the log for deleted messages of such channels, which isn't set.";
/// Instead of a file with all of a long text.
pub const NO_FILE: &str = "This doesn't show all of it. I attach the rest as a file if I have the **Attach Files** permission in this channel.";
/// How long a difference can be before what stayed the same is left out.
const LONG: usize = 3000;
/// How much of that stays next to a change.
const CONTEXT: usize = 100;
/// How similar two versions of a message are for their difference to be easier
/// to read than both.
const SIMILAR: f32 = 0.4;

/// Who an event is about.
#[derive(Clone, Copy, Debug)]
pub struct Person<'a> {
	pub id: Id<UserMarker>,
	pub name: &'a str,
}

impl Display for Person<'_> {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(&person(self.name, self.id))
	}
}

/// Where a message is or was.
#[derive(Clone, Copy, Debug)]
pub struct Place {
	pub guild: Id<GuildMarker>,
	pub channel: Id<ChannelMarker>,
	pub message: Id<MessageMarker>,
}

impl Place {
	pub fn url(self) -> String {
		format!("https://discord.com/channels/{}/{}/{}", self.guild, self.channel, self.message)
	}
}

/// The last line of a card: who did it, if Skyra knows, what the event adds and
/// when it was.
pub fn footer(by: Option<Id<UserMarker>>, more: &str, time: OffsetDateTime) -> String {
	let by = by.map(|by| format!("by {}", moderator(by)));
	let parts = [by, Some(more.to_owned()).filter(|more| !more.is_empty()), Some(at(time, 'f'))];
	parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

pub fn skipped(count: usize) -> Card {
	let events = if count == 1 { "1 event".to_owned() } else { format!("{count} events") };
	Card {
		facts: vec!["There were too many at once.".to_owned()],
		..Card::new(Tone::Amber, format!("**{events} not logged**"))
	}
}

// Members

pub fn joined(user: Person, is_bot: bool, created_at: OffsetDateTime, is_muted: bool) -> Card {
	let mut facts = vec![format!("Account created {}", at(created_at, 'R'))];
	if is_muted {
		facts.push("They left while they were muted, so they are muted again.".to_owned());
	}
	let what = if is_bot { "Bot added" } else { "Joined" };
	Card { facts, ..Card::new(if is_muted { Tone::Amber } else { Tone::Green }, format!("**{what}** · {user}")) }
}

/// Someone who is gone, and what a moderator did if that is why. The roles are
/// for a moderator who wants to give them back, the highest first.
pub fn left(
	user: Person,
	joined_at: Option<OffsetDateTime>,
	roles: &[Id<RoleMarker>],
	action: Option<CaseKind>,
) -> Card {
	let what = match action {
		Some(CaseKind::Kick) => "Kicked",
		Some(CaseKind::Ban) => "Banned",
		Some(CaseKind::Softban) => "Softbanned",
		_ => "Left",
	};
	let joined = joined_at.map(|joined_at| format!("Joined {}", at(joined_at, 'R')));
	let roles = (!roles.is_empty()).then(|| format!("Roles: {}", mentions(roles)));
	let facts = joined.into_iter().chain(roles).collect();
	Card { facts, ..Card::new(Tone::Red, format!("**{what}** · {user}")) }
}

pub fn renamed(user: Person, is_username: bool, before: Option<&str>, after: Option<&str>) -> Card {
	let what = if is_username { "Username" } else { "Nickname" };
	let show = |name: Option<&str>| name.map_or_else(|| "none".to_owned(), escape);
	Card {
		facts: vec![format!("Before: {}", show(before)), format!("Now: {}", show(after))],
		..Card::new(Tone::Blue, format!("**{what} changed** · {user}"))
	}
}

pub fn roles_changed(user: Person, given: &[Id<RoleMarker>], taken: &[Id<RoleMarker>]) -> Card {
	let list = |what, roles: &[Id<RoleMarker>]| {
		let roles = roles.iter().map(|role| format!("<@&{role}>")).collect::<Vec<_>>().join(", ");
		(!roles.is_empty()).then(|| format!("{what}: {roles}"))
	};
	Card {
		facts: [list("Added", given), list("Removed", taken)].into_iter().flatten().collect(),
		..Card::new(Tone::Blue, format!("**Roles changed** · {user}"))
	}
}

/// Someone who joined, left or changed voice channels.
pub fn voice(user: Person, before: Option<Id<ChannelMarker>>, after: Option<Id<ChannelMarker>>) -> Card {
	let (tone, what, fact) = match (before, after) {
		(None, Some(after)) => (Tone::Green, "Joined a voice channel", format!("<#{after}>")),
		(Some(before), Some(after)) => {
			(Tone::Blue, "Changed voice channels", format!("From <#{before}> to <#{after}>"))
		}
		(before, None) => {
			(Tone::Red, "Left a voice channel", before.map(|before| format!("<#{before}>")).unwrap_or_default())
		}
	};
	Card { facts: vec![fact], ..Card::new(tone, format!("**{what}** · {user}")) }
}

// Messages

/// A deleted message. Skyra only has those that were sent a short time before.
pub fn message_deleted(message: Option<&Message>, place: Place) -> Card {
	let jump = format!("[Jump to where it was]({})", place.url());
	let Some(message) = message else {
		return Card {
			facts: vec!["I no longer have what it said, because I only keep messages for a short time.".to_owned()],
			footer: jump,
			..Card::new(Tone::Red, format!("**Message deleted** in <#{}>", place.channel))
		};
	};
	let author = Person { id: message.author.id, name: &message.author.name };
	let is_shown = |attachment: &Attachment| {
		attachment.width.is_some() && attachment.content_type.as_deref().is_some_and(|kind| kind.starts_with("image/"))
	};
	let (images, files) = message.attachments.iter().partition::<Vec<_>, _>(|attachment| is_shown(attachment));
	let content = if message.content.is_empty() { message.embed_text.as_deref() } else { Some(&*message.content) };
	let images = images.into_iter().map(|image| Media {
		url: image.proxy_url.to_string(),
		is_spoiler: filename(&image.url).starts_with("SPOILER_"),
	});
	let embeds = message.embed_images.iter().map(|url| Media { url: url.to_string(), is_spoiler: false });
	let card = Card {
		facts: list_files("With", files.iter().map(|file| &*file.url)).into_iter().collect(),
		quote: content.map(ToOwned::to_owned),
		media: images.chain(embeds).filter(|media| media.url.starts_with("https://")).collect(),
		footer: jump,
		..Card::new(Tone::Red, format!("**Message deleted** · {author} in <#{}>", message.channel_id))
	};
	Card { whole: card.is_long().then(|| card.quote.clone()).flatten(), ..card }
}

/// An edited message, or `None` when nothing that shows has changed.
pub fn message_edited(author: Person, before: Option<&Message>, after: &Message, place: Place) -> Option<Card> {
	let mut facts = vec![];
	let quote = match before {
		None => {
			facts.push(
				"I no longer have what it said before, because I only keep messages for a short time. It now says:"
					.to_owned(),
			);
			after.content.to_string()
		}
		Some(before) => {
			// The rest of an address is a signature that changes.
			let path = |attachment: &Attachment| attachment.url.split('?').next().map(ToOwned::to_owned);
			let removed =
				before.attachments.iter().filter(|old| after.attachments.iter().all(|new| path(new) != path(old)));
			facts.extend(list_files("Removed", removed.map(|file| &*file.url)));
			if before.content == after.content && facts.is_empty() {
				return None;
			}
			if before.content == after.content { String::new() } else { difference(&before.content, &after.content) }
		}
	};
	let card = Card {
		facts,
		quote: Some(quote),
		footer: format!("[Jump to message]({})", place.url()),
		..Card::new(Tone::Blue, format!("**Message edited** · {author} in <#{}>", place.channel))
	};
	let whole = card.is_long().then(|| match before {
		Some(before) => format!("Before:\n{}\n\nNow:\n{}\n", before.content, after.content),
		None => after.content.to_string(),
	});
	Some(Card { whole, ..card })
}

/// Several deleted messages, whose texts are in a file.
pub fn messages_deleted(channel: Id<ChannelMarker>, count: usize) -> Card {
	let messages = if count == 1 { "1 message".to_owned() } else { format!("{count} messages") };
	Card::new(Tone::Red, format!("**{messages} deleted** in <#{channel}>"))
}

/// The deleted messages as plain text, oldest first.
pub fn transcript(channel: &str, messages: &[(Place, Option<&Message>)]) -> String {
	let mut text = format!("Messages deleted in {channel}, oldest first. The times are in UTC.\n");
	for (place, message) in messages {
		let sent_at = sent_at(place.message);
		let (date, time) = (sent_at.date(), sent_at.time());
		let (hour, minute, second) = time.as_hms();
		text.push_str(&format!("\n[{date} {hour:02}:{minute:02}:{second:02}] "));
		let Some(message) = message else {
			text.push_str(&format!("I no longer have this message: {}\n", place.url()));
			continue;
		};
		text.push_str(&format!("{} ({})\n", message.author.name, message.author.id));
		let content = if message.content.is_empty() { message.embed_text.as_deref() } else { Some(&*message.content) };
		let attachments = message.attachments.iter().map(|attachment| &*attachment.url);
		for line in content.into_iter().chain(attachments) {
			text.push_str(line);
			text.push('\n');
		}
	}
	text
}

pub fn images(author: Person, place: Place, media: Vec<Media>) -> Card {
	let what = if media.len() == 1 { "Image sent" } else { "Images sent" };
	Card {
		media,
		footer: format!("[Jump to message]({})", place.url()),
		..Card::new(Tone::Blue, format!("**{what}** · {author} in <#{}>", place.channel))
	}
}

/// The first reaction to a message with an emoji.
pub fn reaction(user: Person, place: Place, emoji: &str, image: Option<String>) -> Card {
	Card {
		facts: vec![emoji.to_owned()],
		thumbnail: image,
		footer: format!("[Jump to message]({})", place.url()),
		..Card::new(Tone::Blue, format!("**New reaction** · {user} in <#{}>", place.channel))
	}
}

// Roles

pub fn role_created(id: Id<RoleMarker>, role: &Role) -> Card {
	let mut facts = vec![];
	if role.color != 0 {
		facts.push(format!("Colour: {}", colour(role.color)));
	}
	if role.hoist {
		facts.push("Shows its members separately".to_owned());
	}
	if role.mentionable {
		facts.push("Everyone can mention it".to_owned());
	}
	if !role.permissions.is_empty() {
		facts.push(format!("Permissions: {}", permissions::names(role.permissions)));
	}
	Card { facts, ..Card::new(Tone::Green, format!("**Role created** · {}", thing(&role.name, id))) }
}

pub fn role_deleted(id: Id<RoleMarker>, role: &Role) -> Card {
	Card::new(Tone::Red, format!("**Role deleted** · {}", thing(&role.name, id)))
}

pub fn role_changed(id: Id<RoleMarker>, before: &Role, after: &Role) -> Option<Card> {
	let mut facts = Changes::default();
	facts.text("Name", Some(&before.name), Some(&after.name));
	facts.value("Colour", before.color, after.color, colour);
	facts.switch("Shows its members separately", before.hoist, after.hoist);
	facts.switch("Everyone can mention it", before.mentionable, after.mentionable);
	facts.value("Position", before.position, after.position, |position| position.to_string());
	facts.permissions("Permissions", before.permissions, after.permissions);
	facts.into_card(format!("**Role changed** · {}", thing(&after.name, id)))
}

// Channels

pub fn channel_created(guild: Id<GuildMarker>, id: Id<ChannelMarker>, channel: &Channel) -> Card {
	let mut facts = vec![format!("Type: {}", kind(channel.kind))];
	facts.extend(channel.parent_id.map(|parent| format!("Category: <#{parent}>")));
	facts.extend(channel.topic.as_deref().map(|topic| format!("Topic: {}", value(topic))));
	if channel.nsfw {
		facts.push("Age-restricted".to_owned());
	}
	if channel.rate_limit_per_user > 0 {
		facts.push(format!("Slowmode: {}", slowmode(channel.rate_limit_per_user)));
	}
	if let Some(limit) = channel.user_limit.filter(|limit| *limit > 0) {
		facts.push(format!("User limit: {limit}"));
	}
	facts.extend(overwrites(guild, &[], &channel.permission_overwrites));
	Card { facts, ..Card::new(Tone::Green, format!("**Channel created** · {}", channel_name(id, channel))) }
}

pub fn channel_deleted(id: Id<ChannelMarker>, channel: &Channel) -> Card {
	let mut facts = vec![format!("Type: {}", kind(channel.kind))];
	facts.extend(channel.parent_id.map(|parent| format!("Category: <#{parent}>")));
	Card { facts, ..Card::new(Tone::Red, format!("**Channel deleted** · {}", channel_name(id, channel))) }
}

pub fn channel_changed(
	guild: Id<GuildMarker>,
	id: Id<ChannelMarker>,
	before: &Channel,
	after: &Channel,
) -> Option<Card> {
	let mut facts = Changes::default();
	// Discord hides what Skyra may not see, which is not a change.
	if before.name.is_some() && after.name.is_some() {
		facts.text("Name", before.name.as_deref(), after.name.as_deref());
		facts.value("Type", before.kind, after.kind, kind);
		facts.option("Category", before.parent_id, after.parent_id, |parent| format!("<#{parent}>"));
		facts.value("Position", before.position, after.position, |position| position.to_string());
		facts.text("Topic", before.topic.as_deref(), after.topic.as_deref());
		facts.switch("Age-restricted", before.nsfw, after.nsfw);
		facts.value("Slowmode", before.rate_limit_per_user, after.rate_limit_per_user, slowmode);
		facts.option("Bitrate", before.bitrate, after.bitrate, |bitrate| format!("{} kbps", bitrate / 1000));
		let limit = |channel: &Channel| channel.user_limit.filter(|limit| *limit > 0);
		facts.option("User limit", limit(before), limit(after), |limit| limit.to_string());
	}
	facts.0.extend(overwrites(guild, &before.permission_overwrites, &after.permission_overwrites));
	facts.into_card(format!("**Channel changed** · {}", channel_name(id, after)))
}

fn overwrites(guild: Id<GuildMarker>, before: &[PermissionOverwrite], after: &[PermissionOverwrite]) -> Vec<String> {
	let target = |overwrite: &PermissionOverwrite| match overwrite.kind {
		PermissionOverwriteType::Member => format!("<@{}>", overwrite.id),
		_ if overwrite.id == guild.cast() => "@everyone".to_owned(),
		_ => format!("<@&{}>", overwrite.id),
	};
	let mut facts = vec![];
	for new in after {
		let old = before.iter().find(|old| old.id == new.id);
		let (allow, deny) = old.map_or((Permissions::empty(), Permissions::empty()), |old| (old.allow, old.deny));
		let neutral = (allow | deny) - (new.allow | new.deny);
		let changes = [("allowed", new.allow - allow), ("denied", new.deny - deny), ("no longer set", neutral)];
		let changes = changes.into_iter().filter(|(_, permissions)| !permissions.is_empty());
		let changes = changes.map(|(what, list)| format!("{what} {}", permissions::names(list))).collect::<Vec<_>>();
		if !changes.is_empty() {
			facts.push(format!("Permissions of {}: {}", target(new), changes.join("; ")));
		}
	}
	let is_gone =
		|old: &&PermissionOverwrite| !(old.allow | old.deny).is_empty() && after.iter().all(|new| new.id != old.id);
	facts.extend(before.iter().filter(is_gone).map(|old| format!("Permissions of {}: removed", target(old))));
	facts
}

fn channel_name(id: Id<ChannelMarker>, channel: &Channel) -> String {
	thing(channel.name.as_deref().unwrap_or("hidden channel"), id)
}

fn kind(kind: ChannelType) -> String {
	match kind {
		ChannelType::GuildText => "text",
		ChannelType::GuildVoice => "voice",
		ChannelType::GuildCategory => "category",
		ChannelType::GuildAnnouncement => "announcements",
		ChannelType::GuildStageVoice => "stage",
		ChannelType::GuildForum => "forum",
		ChannelType::GuildMedia => "media",
		ChannelType::GuildDirectory => "directory",
		_ => "other",
	}
	.to_owned()
}

fn slowmode(seconds: u16) -> String {
	if seconds == 0 { "off".to_owned() } else { duration(Duration::seconds(seconds.into())) }
}

// Emojis

pub fn emoji_created(emoji: &Emoji) -> Card {
	let facts = if emoji.managed { vec!["An integration manages it".to_owned()] } else { vec![] };
	Card { facts, ..emoji_card(Tone::Green, "Emoji added", emoji) }
}

pub fn emoji_deleted(emoji: &Emoji) -> Card {
	emoji_card(Tone::Red, "Emoji removed", emoji)
}

pub fn emoji_changed(before: &Emoji, after: &Emoji) -> Option<Card> {
	let mut facts = Changes::default();
	facts.text("Name", Some(&before.name), Some(&after.name));
	facts.switch("Can be used", before.available, after.available);
	let roles = |roles: &[Id<RoleMarker>]| match roles {
		[] => "everyone".to_owned(),
		roles => roles.iter().map(|role| format!("<@&{role}>")).collect::<Vec<_>>().join(", "),
	};
	if before.roles != after.roles {
		facts.0.push(format!("Who can use it: {} → {}", roles(&before.roles), roles(&after.roles)));
	}
	(!facts.0.is_empty()).then(|| Card { facts: facts.0, ..emoji_card(Tone::Blue, "Emoji changed", after) })
}

fn emoji_card(tone: Tone, what: &str, emoji: &Emoji) -> Card {
	Card {
		thumbnail: Some(emoji_image(emoji.id, emoji.animated)),
		..Card::new(tone, format!("**{what}** · {}", thing(&emoji.name, emoji.id)))
	}
}

pub fn emoji_image(id: impl Display, animated: bool) -> String {
	format!("https://cdn.discordapp.com/emojis/{id}.webp?size=96{}", if animated { "&animated=true" } else { "" })
}

// Server

pub fn server_changed(id: Id<GuildMarker>, before: &GuildMeta, after: &GuildMeta) -> Option<Card> {
	let channel = |channel: Id<ChannelMarker>| format!("<#{channel}>");
	let image = |folder: &'static str| {
		move |hash: ImageHash| format!("[image](https://cdn.discordapp.com/{folder}/{id}/{hash}.webp?size=512)")
	};
	let mut facts = Changes::default();
	facts.text("Name", Some(&before.name), Some(&after.name));
	facts.text("Description", before.description.as_deref(), after.description.as_deref());
	facts.value("Owner", before.owner_id, after.owner_id, moderator);
	facts.option("Icon", before.icon, after.icon, image("icons"));
	facts.option("Banner", before.banner, after.banner, image("banners"));
	facts.option("Invite background", before.splash, after.splash, image("splashes"));
	facts.option("Discovery image", before.discovery_splash, after.discovery_splash, image("discovery-splashes"));
	facts.text("Invite link", before.vanity_url_code.as_deref(), after.vanity_url_code.as_deref());
	facts.value("Verification level", before.verification_level, after.verification_level, words);
	facts.value("Explicit image filter", before.explicit_content_filter, after.explicit_content_filter, words);
	let is_required = |guild: &GuildMeta| guild.mfa_level == MfaLevel::Elevated;
	facts.switch("Moderators need two-factor authentication", is_required(before), is_required(after));
	facts.value(
		"Default notifications",
		before.default_message_notifications,
		after.default_message_notifications,
		words,
	);
	facts.option("Inactive channel", before.afk_channel_id, after.afk_channel_id, channel);
	facts.value("Inactive timeout", before.afk_timeout, after.afk_timeout, |timeout| {
		duration(Duration::seconds(timeout.get().into()))
	});
	facts.option("System messages", before.system_channel_id, after.system_channel_id, channel);
	for (flag, what) in SYSTEM_MESSAGES {
		// The flags turn them off.
		let is_on = |guild: &GuildMeta| !guild.system_channel_flags.contains(flag);
		facts.switch(what, is_on(before), is_on(after));
	}
	facts.option("Rules channel", before.rules_channel_id, after.rules_channel_id, channel);
	facts.option("Updates from Discord", before.public_updates_channel_id, after.public_updates_channel_id, channel);
	facts.switch("Widget", before.widget_enabled, after.widget_enabled);
	facts.option("Widget channel", before.widget_channel_id, after.widget_channel_id, channel);
	facts.value("Main language", &before.preferred_locale, &after.preferred_locale, |locale| locale.to_string());
	facts.value("Boost level", before.premium_tier, after.premium_tier, |tier| u8::from(tier).to_string());
	let boosts = (before.premium_subscription_count, after.premium_subscription_count);
	facts.value("Boosts", boosts.0, boosts.1, |count| count.to_string());
	facts.option("Most members", before.max_members, after.max_members, |count| count.to_string());

	// Discord often changes those that it does not document.
	let new = |these: &GuildMeta, others: &GuildMeta| {
		let is_new = |feature: &&GuildFeature| {
			!matches!(feature, GuildFeature::Unknown(_)) && !others.features.contains(feature)
		};
		these.features.iter().filter(is_new).map(words).collect::<Vec<_>>().join(", ")
	};
	for (what, features) in [("Features added", new(after, before)), ("Features removed", new(before, after))] {
		if !features.is_empty() {
			facts.0.push(format!("{what}: {features}"));
		}
	}
	facts.into_card(format!("**Server changed** · {}", thing(&after.name, id)))
}

const SYSTEM_MESSAGES: [(SystemChannelFlags, &str); 6] = [
	(SystemChannelFlags::SUPPRESS_JOIN_NOTIFICATIONS, "Welcome messages"),
	(SystemChannelFlags::SUPPRESS_JOIN_NOTIFICATION_REPLIES, "Stickers to reply to welcome messages"),
	(SystemChannelFlags::SUPPRESS_PREMIUM_SUBSCRIPTIONS, "Boost messages"),
	(SystemChannelFlags::SUPPRESS_GUILD_REMINDER_NOTIFICATIONS, "Tips for setting the server up"),
	(SystemChannelFlags::SUPPRESS_ROLE_SUBSCRIPTION_PURCHASE_NOTIFICATIONS, "Role subscription messages"),
	(
		SystemChannelFlags::SUPPRESS_ROLE_SUBSCRIPTION_PURCHASE_NOTIFICATION_REPLIES,
		"Stickers to reply to role subscriptions",
	),
];

/// What changed, one line each.
#[derive(Default)]
struct Changes(Vec<String>);

impl Changes {
	fn option<T: PartialEq>(&mut self, what: &str, before: Option<T>, after: Option<T>, show: impl Fn(T) -> String) {
		if before == after {
			return;
		}
		self.0.push(match (before.map(&show), after.map(&show)) {
			(Some(before), Some(after)) => format!("{what}: {after} (was {before})"),
			(None, Some(after)) => format!("{what}: {after} (was not set)"),
			(Some(before), None) => format!("{what}: removed (was {before})"),
			(None, None) => return,
		});
	}

	fn value<T: PartialEq>(&mut self, what: &str, before: T, after: T, show: impl Fn(T) -> String) {
		self.option(what, Some(before), Some(after), show);
	}

	fn text(&mut self, what: &str, before: Option<&str>, after: Option<&str>) {
		self.option(what, before, after, value);
	}

	fn switch(&mut self, what: &str, before: bool, after: bool) {
		if before != after {
			self.0.push(format!("{what}: {}", if after { "yes (was no)" } else { "no (was yes)" }));
		}
	}

	fn permissions(&mut self, what: &str, before: Permissions, after: Permissions) {
		for (change, permissions) in [("added", after - before), ("removed", before - after)] {
			if !permissions.is_empty() {
				self.0.push(format!("{what} {change}: {}", permissions::names(permissions)));
			}
		}
	}

	fn into_card(self, headline: String) -> Option<Card> {
		(!self.0.is_empty()).then(|| Card { facts: self.0, ..Card::new(Tone::Blue, headline) })
	}
}

/// Something with a name and an ID.
fn thing(name: &str, id: impl Display) -> String {
	format!("{}\u{A0}(`{id}`)", escape(name))
}

fn colour(colour: u32) -> String {
	if colour == 0 { "default".to_owned() } else { format!("`#{colour:06x}`") }
}

/// A text in the middle of a line.
fn value(text: &str) -> String {
	escape(&shorten(&text.split_whitespace().collect::<Vec<_>>().join(" "), MAXIMUM_VALUE))
}

/// The name of a variant in words, such as `very high`.
pub(super) fn words(variant: impl Debug) -> String {
	let mut words = String::new();
	for c in format!("{variant:?}").chars() {
		if c.is_uppercase() && !words.is_empty() {
			words.push(' ');
		}
		words.extend(c.to_lowercase());
	}
	words
}

fn filename(url: &str) -> &str {
	url.split('?').next().and_then(|path| path.rsplit('/').next()).unwrap_or_default()
}

fn list_files<'a>(what: &str, urls: impl Iterator<Item = &'a str>) -> Option<String> {
	let names = urls.map(|url| escape(filename(url))).collect::<Vec<_>>();
	(!names.is_empty()).then(|| format!("{what}: {}", names.join(", ")))
}

pub fn sent_at(message: Id<MessageMarker>) -> OffsetDateTime {
	crate::audit::created_at(message)
}

/// What changed in a text: added words are bold and removed ones are crossed
/// out. If most of it changed, it has both versions.
fn difference(before: &str, after: &str) -> String {
	let changes = TextDiff::configure().timeout(std::time::Duration::from_millis(50)).diff_words(before, after);
	if before.trim().is_empty() || after.trim().is_empty() || changes.ratio() < SIMILAR {
		let show = |text: &str| if text.trim().is_empty() { "*nothing*".to_owned() } else { text.to_owned() };
		return format!("**Before:** {}\n**Now:** {}", show(before), show(after));
	}
	let mut parts = Vec::<(ChangeTag, String)>::new();
	for change in changes.iter_all_changes() {
		let text = plain(change.value());
		match parts.last_mut() {
			Some((tag, part)) if *tag == change.tag() => part.push_str(&text),
			_ => parts.push((change.tag(), text)),
		}
	}
	let is_long = parts.iter().map(|(_, part)| length(part)).sum::<usize>() > LONG;
	let last = parts.len() - 1;
	let mut difference = String::new();
	for (index, (tag, mut part)) in parts.into_iter().enumerate() {
		if is_long && tag == ChangeTag::Equal {
			part = leave_out(&part, index > 0, index < last);
		}
		let mark = match tag {
			ChangeTag::Equal => "",
			ChangeTag::Insert => "**",
			ChangeTag::Delete => "~~",
		};
		// Discord does not take a space next to a mark.
		let inner = part.trim();
		if inner.is_empty() || mark.is_empty() {
			difference.push_str(&part);
			continue;
		}
		let start = part.len() - part.trim_start().len();
		let end = start + inner.len();
		difference.push_str(&format!("{}{mark}{inner}{mark}{}", &part[..start], &part[end..]));
	}
	difference
}

/// A text that did not change, without its middle or the end that is next to no
/// change.
fn leave_out(text: &str, has_start: bool, has_end: bool) -> String {
	if length(text) <= 2 * CONTEXT {
		return text.to_owned();
	}
	let start = if has_start { split_at(text, CONTEXT).0 } else { "" };
	let end = if has_end { split_at(text, length(text) - CONTEXT).1 } else { "" };
	format!("{start} […] {end}")
}

/// A word without its formatting. Links, mentions and emojis stay as they are.
fn plain(word: &str) -> String {
	let is_whole = word.starts_with("http://")
		|| word.starts_with("https://")
		|| (word.starts_with('<') && word.trim_end().ends_with('>'));
	if is_whole {
		return word.to_owned();
	}
	let mut plain = String::with_capacity(word.len());
	for c in word.chars() {
		if matches!(c, '\\' | '*' | '_' | '~' | '`' | '|' | '#' | '[' | ']') {
			plain.push('\\');
		}
		plain.push(c);
	}
	plain
}
