use std::sync::LazyLock;

use aether_db::GuildSettings;
use percent_encoding::percent_decode_str;
use regex::Regex;
use twilight_model::id::{Id, marker::GuildMarker};
use unicode_normalization::UnicodeNormalization;

use crate::links;

/// Discord also reads invites without a protocol.
static INVITE: LazyLock<Regex> = LazyLock::new(|| {
	Regex::new(r"(?i-u)(discord\.(?:gg|io|me|plus|link)|invite\.(?:gg|ink)|discord(?:app)?\.com)(?::\d*)?[/\\]")
		.expect("a valid pattern")
});

/// An invite as it is written, where the code ends at the first character that
/// it cannot have.
static WRITTEN: LazyLock<Regex> = LazyLock::new(|| {
	Regex::new(
		r"(?i-u)(?:(discord\.(?:gg|io|me|plus|link)|invite\.(?:gg|ink))(?:/invite)?|(discord(?:app)?\.com)/invite)/([\w-]{2,})",
	)
	.expect("a valid pattern")
});

static DOMAIN: LazyLock<Regex> = LazyLock::new(|| {
	Regex::new(r"discord\.(?:gg|io|me|plus|link)|invite\.(?:gg|ink)|discord(?:app)?\.com").expect("a valid pattern")
});

static DOTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i-u)(?:\.|%2e){2}").expect("a valid pattern"));

/// The most parts to read of paths with dots, as each of those can give several
/// invites.
const MAXIMUM_PARTS: usize = 10_000;

const DOMAINS: [&str; 9] = [
	"discord.gg",
	"discord.com",
	"discordapp.com",
	"discord.io",
	"discord.me",
	"discord.plus",
	"discord.link",
	"invite.gg",
	"invite.ink",
];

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
	let mut invites = Invites { found: Vec::new(), ignored, parts: 0 };
	let cleaned = &*links::clean(content);
	let links = links::find(cleaned);
	for captures in INVITE.captures_iter(cleaned) {
		let (_, [host]) = captures.extract();
		// The slash is part of the path.
		let path = &cleaned[captures.get_match().end() - 1..];
		let end = path.find(|c| links::is_space(c) || c == '<').unwrap_or(path.len());
		invites.read(&host.to_ascii_lowercase(), &path[..end]);
	}
	for link in links.iter().flatten() {
		for host in &link.destinations {
			invites.read(host, &link.path);
		}
	}

	let mut position = 0;
	while let Some(captures) = WRITTEN.captures_at(content, position)
		&& let Some(domain) = captures.get(1).or_else(|| captures.get(2))
	{
		invites.add(&domain.as_str().to_ascii_lowercase(), &["invite".to_owned(), captures[3].to_owned()]);
		// The code can be another one.
		position = domain.end();
	}

	if links.is_none() || invites.parts > MAXIMUM_PARTS {
		// One that was not read may be an invite.
		return vec![Invite { code: "".into(), official: false }];
	}
	invites.found
}

struct Invites<'a> {
	found: Vec<Invite>,
	ignored: &'a [Box<str>],
	/// How many parts were read of paths with dots.
	parts: usize,
}

impl Invites<'_> {
	/// Reads the path of a link. The link may end before any dots in it, so it
	/// also reads the path until each.
	fn read(&mut self, host: &str, path: &str) {
		let domain = DOMAINS.iter().find(|domain| {
			host.strip_suffix(**domain).is_some_and(|subdomain| subdomain.is_empty() || subdomain.ends_with('.'))
		});
		let Some(domain) = domain else { return };
		if self.parts > MAXIMUM_PARTS {
			return;
		}

		let has_dots = DOTS.is_match(path);
		let path = path.split(['?', '#']).next().unwrap_or_default();
		// The first two names, before each part.
		let (mut names, mut parents) = (Vec::<String>::new(), Vec::new());
		for part in path.split(['/', '\\']).skip(1) {
			if has_dots {
				self.parts += 1;
			} else if names.len() == 2 {
				break;
			}
			let text = percent_decode_str(part).decode_utf8_lossy();
			match &*text {
				"." => {}
				".." => {
					self.add(domain, &names);
					names = parents.pop().unwrap_or_default();
				}
				text => {
					parents.push(names.clone());
					let left = 2 - names.len();
					names.extend(text.split('/').filter(|name| !name.is_empty()).take(left).map(ToOwned::to_owned));
				}
			}
		}
		self.add(domain, &names);
	}

	/// Adds the invite, and the one before an underscore in the middle. Markdown
	/// may also end the link there.
	fn add(&mut self, domain: &str, names: &[String]) {
		let Some(invite) = read_invite(domain, names) else { return };
		let shorter = invite.code.split_once('_').filter(|_| invite.official);
		let shorter = shorter.and_then(|(code, _)| Invite::new(code, true));
		for invite in [Some(invite), shorter].into_iter().flatten() {
			let is_ignored = invite.official && self.ignored.contains(&invite.code);
			if !is_ignored && !self.found.contains(&invite) {
				self.found.push(invite);
			}
		}
	}
}

/// Whether a text has the domain of an invite, however it is written.
fn has_domain(content: &str) -> bool {
	let text = content.replace(['\t', '\n', '\r', '\u{c}', '\\'], "");
	let decoded = percent_decode_str(&text).decode_utf8_lossy();
	[&*text, &*decoded].into_iter().any(|text| {
		let text = text.nfkd().collect::<String>().replace('\u{3002}', ".").to_lowercase();
		DOMAIN.is_match(&IGNORABLE.replace_all(&text, ""))
	})
}

fn read_invite(domain: &str, names: &[String]) -> Option<Invite> {
	let is_long = matches!(domain, "discord.com" | "discordapp.com");
	let (code, has_prefix) = match names {
		[prefix, names @ ..] if prefix.eq_ignore_ascii_case("invite") => (names.first(), true),
		names => (names.first(), false),
	};
	if is_long && !has_prefix {
		return None;
	}
	let code = match code {
		Some(code) => code,
		None if has_prefix && !is_long => "invite",
		None => return None,
	};
	let code = code.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-')).next()?;
	let is_official = is_long || domain == "discord.gg";
	// Discord's codes have no underscores, so those at the end are of Markdown.
	Invite::new(if is_official { code.trim_end_matches('_') } else { code }, is_official)
}
