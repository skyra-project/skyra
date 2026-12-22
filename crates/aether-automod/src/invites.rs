use std::sync::LazyLock;

use aether_db::GuildSettings;
use regex::Regex;
use twilight_model::id::{Id, marker::GuildMarker};

static INVITE: LazyLock<Regex> = LazyLock::new(|| {
	Regex::new(r"(?i)(discord\.(?:gg|io|me|plus|link)|invite\.(?:gg|ink)|discord(?:app)?\.com/invite)/([0-9a-z_-]{2,})")
		.expect("a valid pattern")
});

/// An invite in a message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Invite<'a> {
	/// As written, such as `discord.gg/skyra`.
	pub url: &'a str,
	pub code: &'a str,
	/// Whether the code is one of Discord's. The others are of sites that
	/// redirect to an invite, and are always blocked.
	pub official: bool,
}

/// What Discord says about a code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InviteTarget {
	Invalid,
	Guild(Id<GuildMarker>),
	/// A group or a friend.
	Other,
}

impl InviteTarget {
	pub fn is_allowed(self, settings: &GuildSettings, guild: Id<GuildMarker>) -> bool {
		match self {
			Self::Invalid => true,
			Self::Guild(target) => target == guild || settings.selfmod_invites_ignored_guilds.contains(&target),
			Self::Other => false,
		}
	}
}

/// The invites in a text that are not allowed by their code, without repeats.
pub fn find<'a>(content: &'a str, ignored: &[Box<str>]) -> Vec<Invite<'a>> {
	let mut invites = Vec::<Invite>::new();
	for captures in INVITE.captures_iter(content) {
		let (url, [source, code]) = captures.extract();
		let source = source.to_ascii_lowercase();
		let official = source == "discord.gg" || source.ends_with("/invite");
		let is_known = invites.iter().any(|invite| invite.url == url);
		if !is_known && !(official && ignored.iter().any(|ignored| **ignored == *code)) {
			invites.push(Invite { url, code, official });
		}
	}
	invites
}
