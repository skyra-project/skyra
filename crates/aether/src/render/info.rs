//! The answers of the commands that only look something up.

use aether_store::{Guild, Role};
use time::{Duration, OffsetDateTime};
use twilight_model::{
	channel::{
		ChannelType,
		message::{
			Component,
			component::{Button, ButtonStyle},
		},
	},
	guild::Permissions,
	id::{Id, marker::RoleMarker},
	user::User,
	util::{ImageHash, Timestamp},
};

use super::{
	Card, Media, Tone, at,
	commands::{refusal, row},
	duration, escape,
	logs::words,
	moderator,
	permissions::names,
	person,
	roles::roles as mentions,
};
use crate::audit::created_at;

const WEBSITE: &str = "https://skyra.pw";
const PRIVACY: &str = "https://skyra.pw/privacy";
const TERMS: &str = "https://github.com/skyra-project/skyra/blob/main/.github/TERMS_OF_SERVICE.md";
const REPOSITORY: &str = "https://github.com/skyra-project/skyra";
const SUPPORT: &str = "https://discord.gg/6gakFR2";
const DONATE: &str = "https://donate.skyra.pw";

/// Someone who is in the server.
pub struct Member<'a> {
	pub joined_at: Option<Timestamp>,
	pub boosting_since: Option<Timestamp>,
	/// The highest first.
	pub roles: &'a [Id<RoleMarker>],
	/// Those worth showing.
	pub permissions: Permissions,
}

/// What Skyra is in.
#[derive(Default)]
pub struct Numbers {
	pub servers: u64,
	pub members: u64,
	pub channels: u64,
}

pub fn not_a_member(name: &str) -> String {
	refusal(&format!("**{}** isn't in this server.", escape(name)), "")
}

pub fn no_avatar(name: &str) -> String {
	refusal(&format!("**{}** doesn't have an avatar.", escape(name)), "")
}

/// The permissions that a member has of those to list, and the others if they
/// are listed too.
pub fn permissions(user: &User, all: Permissions, has: Permissions, missing: Option<Permissions>) -> Vec<Component> {
	let mut facts = vec![];
	if all.contains(Permissions::ADMINISTRATOR) {
		facts.push("They can do everything, as they own the server or have **Administrator**.".to_owned());
	} else {
		facts.push(format!(
			"**Can:** {}",
			none_or(has, if all.is_empty() { "nothing" } else { "nothing about moderation" })
		));
		if let Some(missing) = missing {
			facts.push(format!("**Can't:** {}", none_or(missing, "nothing is missing")));
		}
	}
	let footer = "In the whole server. Channels can allow or deny more.".to_owned();
	Card { facts, footer, ..Card::new(Tone::Blue, format!("**Permissions** · {}", person(&user.name, user.id))) }
		.build()
}

fn none_or(permissions: Permissions, none: &str) -> String {
	if permissions.is_empty() { none.to_owned() } else { names(permissions) }
}

pub fn user(user: &User, member: Option<Member>) -> Vec<Component> {
	let mut facts = vec![];
	match member {
		Some(member) => {
			facts.extend(member.joined_at.map(|time| format!("**Joined:** {}", since(time_of(time)))));
			facts.extend(member.boosting_since.map(|time| format!("**Boosts since:** {}", since(time_of(time)))));
			if !member.roles.is_empty() {
				facts.push(format!("**Roles ({}):** {}", member.roles.len(), mentions(member.roles)));
			}
			if member.permissions.contains(Permissions::ADMINISTRATOR) {
				facts.push("**Key permissions:** all of them".to_owned());
			} else if !member.permissions.is_empty() {
				facts.push(format!("**Key permissions:** {}", names(member.permissions)));
			}
		}
		None => facts.push("Not in this server.".to_owned()),
	}
	let what = if user.bot { "Bot" } else { "User" };
	let mut components = Card {
		facts,
		thumbnail: Some(avatar_of(user, 256)),
		footer: format!("Account made {}", since(created_at(user.id))),
		..Card::new(Tone::Blue, format!("**{what}** · {}", person(&user.name, user.id)))
	}
	.build();
	components.push(row(vec![
		link("Avatar", avatar_of(user, 4096)),
		link("Profile", format!("discord://-/users/{}", user.id)),
	]));
	components
}

/// `None` when they have none.
pub fn avatar(user: &User, size: u16) -> Option<Vec<Component>> {
	user.avatar?;
	let url = avatar_of(user, size);
	let card = Card {
		footer: format!("[Open it in the browser]({url})"),
		media: vec![Media { url, is_spoiler: false }],
		..Card::new(Tone::Blue, format!("**Avatar** · {}", person(&user.name, user.id)))
	};
	Some(card.build())
}

/// The roles are without @everyone, and the highest comes first.
pub fn guild(guild: &Guild, roles: &[Id<RoleMarker>]) -> Vec<Component> {
	let meta = &guild.meta;
	let count = |kinds: &[ChannelType]| guild.channels.values().filter(|channel| kinds.contains(&channel.kind)).count();
	let channels = [
		(count(&[ChannelType::GuildText, ChannelType::GuildAnnouncement]), "text"),
		(count(&[ChannelType::GuildVoice, ChannelType::GuildStageVoice]), "voice"),
		(count(&[ChannelType::GuildForum, ChannelType::GuildMedia]), "forum"),
	];
	let channels = channels.iter().filter(|(count, _)| *count > 0).map(|(count, what)| format!("{count} {what}"));
	let channels = channels.collect::<Vec<_>>().join(", ");

	let mut facts = vec![
		format!("**Owner:** {}", moderator(meta.owner_id)),
		format!("**Members:** {}", number(meta.member_count)),
		format!("**Channels:** {}", if channels.is_empty() { "none that I can see" } else { &channels }),
	];
	if let Some(channel) = meta.afk_channel_id {
		let after = duration(Duration::seconds(meta.afk_timeout.get().into()));
		facts.push(format!("**Inactive channel:** <#{channel}> after {after}"));
	}
	facts.push(format!("**Verification level:** {}", words(meta.verification_level)));
	if !roles.is_empty() {
		facts.push(format!("**Roles ({}):** {}", roles.len(), mentions(roles)));
	}
	let image = |folder: &str, hash: ImageHash, size| image(&format!("{folder}/{}", guild.id), hash, size);
	let images = [
		("Icon", "icons", meta.icon),
		("Banner", "banners", meta.banner),
		("Invite background", "splashes", meta.splash),
		("Discovery image", "discovery-splashes", meta.discovery_splash),
	];
	let images =
		images.iter().filter_map(|(name, folder, hash)| Some(format!("[{name}]({})", image(folder, (*hash)?, 4096))));
	let images = images.collect::<Vec<_>>();
	if !images.is_empty() {
		facts.push(format!("**Images:** {}", images.join(", ")));
	}
	Card {
		facts,
		thumbnail: meta.icon.map(|icon| image("icons", icon, 256)),
		footer: format!("Made {}", since(created_at(guild.id))),
		..Card::new(Tone::Blue, format!("**Server** · {}\u{A0}(`{}`)", escape(&meta.name), guild.id))
	}
	.build()
}

/// With how many roles are below it, and how many there are without @everyone.
pub fn role(id: Id<RoleMarker>, role: &Role, is_everyone: bool, below: usize, count: usize) -> Vec<Component> {
	let yes = |yes| if yes { "yes" } else { "no" };
	let mut facts = vec![];
	if is_everyone {
		facts.push("Every member has it.".to_owned());
	} else {
		if role.color != 0 {
			facts.push(format!("**Color:** `#{:06X}`", role.color));
		}
		facts.push(format!("**Position:** {below} of {count}, counted from the lowest"));
		facts.push(format!("**Shown separately:** {}", yes(role.hoist)));
		facts.push(format!("**Everyone can mention it:** {}", yes(role.mentionable)));
		if role.managed {
			facts.push("An app, a subscription or Server Boosting manages it, so nobody can give it.".to_owned());
		}
	}
	let permissions = if role.permissions.contains(Permissions::ADMINISTRATOR) {
		"all of them".to_owned()
	} else {
		none_or(role.permissions, "none")
	};
	facts.push(format!("**Permissions:** {permissions}"));
	let name = if is_everyone { "everyone".to_owned() } else { escape(&role.name) };
	Card {
		facts,
		footer: format!("Made {}", since(created_at(id))),
		..Card::new(Tone::Blue, format!("**Role** · {name}\u{A0}(`{id}`)"))
	}
	.build()
}

pub fn skyra(numbers: &Numbers, started_at: OffsetDateTime, invite: String) -> Vec<Component> {
	let facts = vec![
		format!("I'm [Skyra]({WEBSITE}), a bot that helps you to moderate your server."),
		format!("**Servers:** {}", number(numbers.servers)),
		format!("**Members:** {}", number(numbers.members)),
		format!("**Channels:** {}", number(numbers.channels)),
		format!("**Running since:** {}", since(started_at)),
		format!("[Privacy policy]({PRIVACY}) · [Terms of service]({TERMS})"),
	];
	let version = env!("CARGO_PKG_VERSION");
	let mut components = Card {
		facts,
		footer: format!("Aether {version}, written in Rust with [Twilight](https://twilight.rs)"),
		..Card::new(Tone::Blue, "**About me**".to_owned())
	}
	.build();
	components.push(row(vec![
		link("Add me to your server", invite),
		link("Support server", SUPPORT.to_owned()),
		link("GitHub", REPOSITORY.to_owned()),
		link("Donate", DONATE.to_owned()),
	]));
	components
}

fn link(label: &str, url: String) -> Component {
	Component::Button(Button {
		custom_id: None,
		disabled: false,
		emoji: None,
		id: None,
		label: Some(label.to_owned()),
		sku_id: None,
		style: ButtonStyle::Link,
		url: Some(url),
	})
}

fn avatar_of(user: &User, size: u16) -> String {
	match user.avatar {
		Some(hash) => image(&format!("avatars/{}", user.id), hash, size),
		None => format!("https://cdn.discordapp.com/embed/avatars/{}.png", (user.id.get() >> 22) % 6),
	}
}

fn image(folder: &str, hash: ImageHash, size: u16) -> String {
	let animated = if hash.is_animated() { "&animated=true" } else { "" };
	format!("https://cdn.discordapp.com/{folder}/{hash}.webp?size={size}{animated}")
}

fn since(time: OffsetDateTime) -> String {
	format!("{} ({})", at(time, 'D'), at(time, 'R'))
}

fn time_of(time: Timestamp) -> OffsetDateTime {
	OffsetDateTime::from_unix_timestamp(time.as_secs()).unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

/// Such as `1,234,567`.
fn number(number: u64) -> String {
	let digits = number.to_string();
	let mut text = String::new();
	for (index, digit) in digits.chars().enumerate() {
		if index > 0 && (digits.len() - index).is_multiple_of(3) {
			text.push(',');
		}
		text.push(digit);
	}
	text
}
