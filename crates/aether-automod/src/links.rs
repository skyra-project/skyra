use std::{borrow::Cow, collections::HashSet, net::Ipv4Addr, sync::LazyLock};

use regex::Regex;
use url::Host;

/// Written by `scripts/tlds.mjs`.
static TLDS: LazyLock<HashSet<&str>> = LazyLock::new(|| include_str!("../data/tlds.txt").lines().collect());

/// Browsers read a backslash as a slash, and skip extra ones.
static START: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(r"(?i)https?:[/\\]*|//[/\\]*|www\.").expect("a valid pattern"));

static PROTOCOL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)https?:$").expect("a valid pattern"));

/// What can end a link in Discord's Markdown.
static MARKDOWN: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(r"[*|`~)\]>]|_(?:[^0-9A-Za-z]|$)").expect("a valid pattern"));

/// A backslash that Markdown removes from the target of a masked link.
static ESCAPE: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(r"\\([^0-9A-Za-z\s\x{feff}]|\x{85})").expect("a valid pattern"));

/// A link in a text.
pub struct Link {
	/// The hosts it may lead to, as browsers write them. There are several when
	/// that depends on how much of the text Discord takes as the link.
	pub hosts: Vec<String>,
	/// What follows the host. It may have text that is not part of the link.
	pub path: String,
	/// Whether it starts with `www.` instead of a protocol.
	is_bare: bool,
}

/// Whether the content links to a host that is not allowed.
pub fn has_blocked(content: &str, allowed: &[Box<str>]) -> bool {
	let links = find(content);
	if links.is_empty() {
		return false;
	}
	let allowed = allowed.iter().map(|entry| Allowed::new(entry)).collect::<Vec<_>>();
	let is_allowed = |host: &str| is_discord(host) || allowed.iter().any(|entry| entry.allows(host));
	links.iter().any(|link| {
		let is_allowed =
			|host: &String| is_allowed(host) || link.is_bare && host.strip_prefix("www.").is_some_and(is_allowed);
		!link.hosts.iter().all(is_allowed)
	})
}

/// The links in a text, without those inside the path of another.
pub fn find(content: &str) -> Vec<Link> {
	let content = &*clean(content);
	let mut links = content.split(|c| is_space(c) || c == '<').flat_map(find_in_word).collect::<Vec<_>>();
	// Between brackets, a link can have characters that end it elsewhere.
	for (index, _) in content.match_indices('<') {
		let text = &content[index + 1..];
		if starts_link(text) {
			links.extend(find_in_brackets(&text[..text.find([' ', '>']).unwrap_or(text.len())]));
		}
	}
	for (index, _) in content.match_indices("](") {
		let text = content[index + 2..].trim_start_matches(|c| is_space(c) || c == '<');
		if starts_link(text) {
			links.extend(find_in_brackets(&ESCAPE.replace_all(masked_target(text), "$1")));
		}
	}
	links
}

/// The text without the characters that Markdown removes before it reads it.
pub fn clean(content: &str) -> Cow<'_, str> {
	if content.contains('\u{c}') { content.replace('\u{c}', "").into() } else { content.into() }
}

/// What JavaScript's `\s` matches.
pub fn is_space(c: char) -> bool {
	c.is_whitespace() && c != '\u{85}' || c == '\u{feff}'
}

/// Browsers remove these from any part of a link.
fn is_removed(c: char) -> bool {
	matches!(c, '\t' | '\n' | '\r')
}

fn starts_link(text: &str) -> bool {
	let mut start = text.chars().filter(|c| !is_removed(*c)).skip_while(|c| *c <= ' ');
	"http".chars().all(|expected| start.next().is_some_and(|c| c.eq_ignore_ascii_case(&expected)))
}

/// The target of `[label](target)`. Parentheses inside it may have spaces.
fn masked_target(text: &str) -> &str {
	let (mut position, last_close) = (0, text.rfind(')').unwrap_or(0));
	while let Some(c) = text[position..].chars().next() {
		if c == ')' || is_space(c) {
			break;
		}
		position += c.len_utf8();
		if c == '(' && position <= last_close {
			position += text[position..].find(')').map_or(0, |index| index + 1);
		} else if c == '\\' {
			position += text[position..].chars().next().map_or(0, char::len_utf8);
		}
	}
	&text[..position]
}

fn find_in_brackets(text: &str) -> Option<Link> {
	let text = text.replace(is_removed, "");
	let text = text.trim_start_matches(|c| c <= ' ');
	let start = START.find(text).filter(|start| start.start() == 0)?;
	Link::read(start.as_str(), true, &text[start.end()..])
}

fn find_in_word(word: &str) -> impl Iterator<Item = Link> {
	let mut position = 0;
	std::iter::from_fn(move || {
		loop {
			let start = START.find_at(word, position)?;
			let rest = &word[start.end()..];
			// The protocol may already be part of a text that was not a link.
			let slashes = start.start() + start.as_str().find(['/', '\\']).unwrap_or_default();
			let has_protocol = PROTOCOL.is_match(&word[word.floor_char_boundary(slashes.saturating_sub(6))..slashes]);
			let Some(link) = Link::read(start.as_str(), has_protocol, rest) else {
				position = start.end() + rest.find(|c| !is_host(c)).unwrap_or(rest.len());
				continue;
			};
			// Discord takes everything up to a space as the path, but only of links
			// that start like this.
			let is_link = matches!(start.as_str(), "http://" | "https://");
			let end = MARKDOWN.find(rest).map_or(rest.len(), |markdown| markdown.start());
			let authority = rest.len() - link.path.len();
			position = start.end() + if is_link { end.max(authority) } else { authority };
			return Some(link);
		}
	})
}

impl Link {
	fn read(start: &str, has_protocol: bool, rest: &str) -> Option<Self> {
		let is_bare = start.ends_with('.');
		let (authority, path) = rest.split_at(rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len()));

		let mut hosts = Vec::new();
		if is_bare {
			let end = authority.find(|c| !is_host(c)).unwrap_or(authority.len());
			read_hosts(&format!("www.{}", &authority[..end]), false, &mut hosts);
		} else {
			// What is before an `@` is a user name, unless the link ends before it.
			for part in authority.split('@') {
				let mut part = part;
				if part.starts_with('[')
					&& let Some(end) = part.find(']')
				{
					hosts.extend(host(&part[..=end], true));
					part = &part[end + 1..];
				}
				// Browsers accept most symbols in a host, but Markdown may end it there.
				let whole = part.split(':').next().unwrap_or_default();
				if !whole.chars().all(is_host) {
					hosts.extend(host(whole, false));
				}
				for (index, text) in part.split(|c| !is_host(c)).enumerate() {
					read_hosts(text, index == 0 && has_protocol, &mut hosts);
				}
			}
		}
		(!hosts.is_empty()).then(|| Self { hosts, path: path.to_owned(), is_bare })
	}
}

fn is_host(c: char) -> bool {
	!c.is_ascii() || c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '%')
}

/// Adds the host of a text, and the ones before an underscore that can end a
/// link in Markdown.
fn read_hosts(text: &str, is_number_allowed: bool, hosts: &mut Vec<String>) {
	let italic = text.match_indices('_').map(|(index, _)| index).find(|index| {
		text[index + 1..].chars().next().is_some_and(|next| next != '_' && !next.is_ascii_alphanumeric())
	});
	for end in [Some(text.len()), text.find("__"), italic].into_iter().flatten() {
		hosts.extend(read_host(&text[..end], is_number_allowed));
	}
}

/// The host of a text, or the one that people may read in it when other text
/// follows without a space.
fn read_host(text: &str, is_number_allowed: bool) -> Option<String> {
	let until = |is_end: &dyn Fn(char) -> bool| &text[..text.find(is_end).unwrap_or(text.len())];
	let letters = until(&|c| !c.is_ascii() && !c.is_alphanumeric() && !is_full_stop(c));
	// Latin letters are part of the same word.
	let latin = until(&|c| !matches!(c, '\0'..'\u{250}' | '\u{1e00}'..'\u{1f00}'));
	[text, letters, latin].into_iter().find_map(|text| host(text, is_number_allowed))
}

/// Browsers read these as full stops.
fn is_full_stop(c: char) -> bool {
	matches!(c, '\u{3002}' | '\u{ff0e}' | '\u{ff61}')
}

/// The host as a browser reads it, if it can exist.
fn host(text: &str, is_number_allowed: bool) -> Option<String> {
	let trimmed = text.trim_matches(['.', '-', '_']);
	// Without them, an accent that follows has nothing to be on.
	match Host::parse(trimmed).or_else(|_| Host::parse(text)).ok()? {
		Host::Domain(domain) => {
			let domain = domain.trim_matches('.');
			let has_tld = domain.rsplit_once('.').is_some_and(|(_, tld)| TLDS.contains(tld));
			let exists = domain == "localhost" || has_tld && domain.split('.').all(|label| !label.is_empty());
			exists.then(|| domain.to_owned())
		}
		// Any number is an address, so `//2` is only one with a protocol.
		Host::Ipv4(address) => (is_number_allowed || text.parse::<Ipv4Addr>().is_ok()).then(|| address.to_string()),
		Host::Ipv6(address) => Some(format!("[{address}]")),
	}
}

/// An entry of the allowed links.
struct Allowed {
	domain: String,
	/// `*.example.com` allows the subdomains of `example.com`, and any other entry
	/// only itself.
	is_wildcard: bool,
}

impl Allowed {
	fn new(entry: &str) -> Self {
		let (domain, is_wildcard) = entry.strip_prefix("*.").map_or((entry, false), |domain| (domain, true));
		let domain = match domain.is_ascii() {
			true => domain.to_ascii_lowercase(),
			false => Host::parse(domain).map_or_else(|_| domain.to_owned(), |domain| domain.to_string()),
		};
		Self { domain, is_wildcard }
	}

	fn allows(&self, host: &str) -> bool {
		match host.strip_suffix(&self.domain) {
			Some(subdomain) if self.is_wildcard => subdomain.len() > 1 && subdomain.ends_with('.'),
			rest => !self.is_wildcard && rest == Some(""),
		}
	}
}

/// Discord's own domains, with at most one subdomain.
fn is_discord(host: &str) -> bool {
	["discord.com", "discordapp.com", "discordapp.net", "discord.gg"].iter().any(|domain| {
		host.strip_suffix(domain).is_some_and(|rest| {
			rest.is_empty() || rest.strip_suffix('.').is_some_and(|subdomain| !subdomain.contains('.'))
		})
	})
}
