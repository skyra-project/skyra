use std::sync::LazyLock;

use aether_db::GuildSettings;
use regex::Regex;
use twilight_model::id::{Id, marker::GuildMarker};
use unicode_normalization::UnicodeNormalization;
use url::Url;

use crate::links;

/// Discord also reads invites without a protocol.
static INVITE: LazyLock<Regex> = LazyLock::new(|| {
	Regex::new(r"(?i)(discord\.(?:gg|io|me|plus|link)|invite\.(?:gg|ink)|discord(?:app)?\.com)(?::\d*)?[/\\]")
		.expect("a valid pattern")
});

static DOMAIN: LazyLock<Regex> = LazyLock::new(|| {
	Regex::new(r"discord\.(?:gg|io|me|plus|link)|invite\.(?:gg|ink)|discord(?:app)?\.com").expect("a valid pattern")
});

/// Browsers ignore these in a host.
static IGNORABLE: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(r"\p{Default_Ignorable_Code_Point}").expect("a valid pattern"));

/// An invite in a message.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Invite {
	pub code: Box<str>,
	/// Whether the code is one of Discord's. The others are of sites that
	/// redirect to an invite, and are always blocked.
	pub official: bool,
}

impl Invite {
	fn new(code: &str, official: bool) -> Option<Self> {
		(code.len() >= 2).then(|| Self { code: code.into(), official })
	}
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
pub fn find(content: &str, ignored: &[Box<str>]) -> Vec<Invite> {
	if !has_domain(content) {
		return vec![];
	}
	let content = &*links::clean(content);
	let plain = INVITE.captures_iter(content).map(|captures| {
		let (_, [host]) = captures.extract();
		// The slash is part of the path.
		let path = content[captures.get_match().end() - 1..]
			.split(|c| links::is_space(c) || c == '<')
			.next()
			.unwrap_or_default();
		(host.to_ascii_lowercase(), path.to_owned())
	});
	let Some(links) = links::find(content) else {
		// One of them may be an invite.
		return vec![Invite { code: "".into(), official: false }];
	};
	let linked = links.iter().flat_map(|link| link.destinations().iter().map(|host| (host.clone(), link.path.clone())));

	let mut invites = Vec::new();
	for invite in plain.chain(linked).flat_map(|(host, path)| read(&host, &path)) {
		let is_ignored = invite.official && ignored.contains(&invite.code);
		if !is_ignored && !invites.contains(&invite) {
			invites.push(invite);
		}
	}
	invites
}

/// Whether a text has the domain of an invite, however it is written.
fn has_domain(content: &str) -> bool {
	let text = content.replace(['\t', '\n', '\r', '\u{c}', '\\'], "");
	let decoded = percent_encoding::percent_decode_str(&text).decode_utf8_lossy();
	[&*text, &*decoded].into_iter().any(|text| {
		let text = text.nfkd().collect::<String>().replace('\u{3002}', ".").to_lowercase();
		DOMAIN.is_match(&IGNORABLE.replace_all(&text, ""))
	})
}

/// The invite, and the one before an underscore in the middle. Markdown may also
/// end the link there.
fn read(host: &str, path: &str) -> impl Iterator<Item = Invite> + use<> {
	let invite = read_path(host, path);
	let shorter = invite.as_ref().filter(|invite| invite.official).and_then(|invite| invite.code.split_once('_'));
	let shorter = shorter.and_then(|(code, _)| Invite::new(code, true));
	invite.into_iter().chain(shorter)
}

fn read_path(host: &str, path: &str) -> Option<Invite> {
	let is_on = |domains: &[&str]| {
		domains.iter().any(|domain| {
			host.strip_suffix(domain).is_some_and(|subdomain| subdomain.is_empty() || subdomain.ends_with('.'))
		})
	};
	let is_short = is_on(&["discord.gg"]);
	let is_long = is_on(&["discord.com", "discordapp.com"]);
	let is_other = is_on(&["discord.io", "discord.me", "discord.plus", "discord.link", "invite.gg", "invite.ink"]);
	if !is_short && !is_long && !is_other {
		return None;
	}

	// The parser resolves backslashes and dots like a browser.
	let url = Url::parse(&format!("https://discord.gg{path}")).ok()?;
	let path = percent_encoding::percent_decode_str(url.path()).decode_utf8_lossy();
	let mut segments = path.split('/').filter(|segment| !segment.is_empty()).peekable();
	let has_prefix = segments.next_if(|segment| segment.eq_ignore_ascii_case("invite")).is_some();
	if is_long && !has_prefix {
		return None;
	}
	let code = match segments.next() {
		Some(segment) => segment,
		None if has_prefix && !is_long => "invite",
		None => return None,
	};
	let code = code.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-')).next()?;
	// Discord's codes have no underscores, so those at the end are of Markdown.
	Invite::new(if is_other { code } else { code.trim_end_matches('_') }, !is_other)
}
