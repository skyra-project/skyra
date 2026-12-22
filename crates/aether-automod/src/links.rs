use std::{collections::HashSet, net::Ipv4Addr, sync::LazyLock};

use regex::Regex;
use url::Host;

/// Written by `scripts/tlds.mjs`.
static TLDS: LazyLock<HashSet<&str>> = LazyLock::new(|| include_str!("../data/tlds.txt").lines().collect());

/// Browsers read a backslash as a slash, and skip extra ones.
static START: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(r"(?i)https?:[/\\]*|//[/\\]*|www\.").expect("a valid pattern"));

/// What can end a link in Discord's Markdown.
static MARKDOWN: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(r"[*|`~)\]>]|_(?:[^0-9A-Za-z]|$)").expect("a valid pattern"));

/// A link in a text.
pub struct Link<'a> {
	/// The hosts it may lead to, as browsers write them. There are several when
	/// that depends on how much of the text Discord takes as the link.
	pub hosts: Vec<String>,
	/// What follows the host. It may have text that is not part of the link.
	pub path: &'a str,
	/// Whether it starts with `www.` instead of a protocol.
	is_bare: bool,
}

impl Link<'_> {
	fn is_allowed(&self, allowed: &[Box<str>]) -> bool {
		let is_allowed = |host: &str| is_discord(host) || allowed.iter().any(|entry| allows(entry, host));
		self.hosts
			.iter()
			.all(|host| is_allowed(host) || self.is_bare && host.strip_prefix("www.").is_some_and(is_allowed))
	}
}

/// Whether the content links to a host that is not allowed.
pub fn has_blocked(content: &str, allowed: &[Box<str>]) -> bool {
	find(content).any(|link| !link.is_allowed(allowed))
}

/// The links in a text, without those inside the path of another.
pub fn find(content: &str) -> impl Iterator<Item = Link<'_>> {
	content.split(|c: char| c.is_whitespace() || matches!(c, '<' | '\u{feff}')).flat_map(find_in_word)
}

fn find_in_word(word: &str) -> impl Iterator<Item = Link<'_>> {
	let mut position = 0;
	std::iter::from_fn(move || {
		loop {
			let start = START.find_at(word, position)?;
			let is_bare = start.as_str().ends_with('.');
			let from = if is_bare { start.start() } else { start.end() };
			let rest = &word[from..];
			let (authority, path) = rest.split_at(rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len()));

			let first = host_text(authority);
			let mut hosts = Vec::new();
			if is_bare {
				hosts.extend(host(first, false));
			} else {
				// What is before an `@` is a user name, unless the link ends before it.
				// Browsers accept most symbols in a host, but Markdown may end it there.
				let has_protocol = !start.as_str().starts_with('/');
				for part in authority.split('@') {
					let (short, long) = (host_text(part), without_port(part));
					hosts.extend(host(short, has_protocol));
					if short != long {
						hosts.extend(host(long, has_protocol));
					}
				}
			}
			if hosts.is_empty() {
				position = start.end().max(from + first.len());
				continue;
			}

			// Discord takes everything up to a space as the path, but only of links
			// that start like this.
			let is_link = matches!(start.as_str(), "http://" | "https://");
			let end = MARKDOWN.find(rest).map_or(rest.len(), |markdown| markdown.start());
			position = from + if is_link { end.max(authority.len()) } else { authority.len() };
			return Some(Link { hosts, path, is_bare });
		}
	})
}

/// The start of the text that can be a domain or an IP address.
fn host_text(text: &str) -> &str {
	if text.starts_with('[') {
		return without_port(text);
	}
	let is_host = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '%') || !c.is_ascii();
	text.split(|c| !is_host(c)).next().unwrap_or_default()
}

fn without_port(text: &str) -> &str {
	let end = if text.starts_with('[') { text.find(']').map(|index| index + 1) } else { text.find(':') };
	&text[..end.unwrap_or(text.len())]
}

/// The host as a browser reads it, if it can exist.
fn host(text: &str, has_protocol: bool) -> Option<String> {
	match Host::parse(text.trim_end_matches(['.', '-', '_'])).ok()? {
		Host::Domain(domain) => {
			let has_tld = domain.rsplit_once('.').is_some_and(|(_, tld)| TLDS.contains(tld));
			let exists = domain == "localhost" || has_tld && domain.split('.').all(|label| !label.is_empty());
			exists.then_some(domain)
		}
		// Any number is an address, so `//2` is only one with a protocol.
		Host::Ipv4(address) => (has_protocol || text.parse::<Ipv4Addr>().is_ok()).then(|| address.to_string()),
		Host::Ipv6(address) => Some(format!("[{address}]")),
	}
}

/// `*.example.com` allows the subdomains of `example.com`, and any other entry
/// only itself.
fn allows(entry: &str, host: &str) -> bool {
	let (domain, is_wildcard) = entry.strip_prefix("*.").map_or((entry, false), |domain| (domain, true));
	let domain = match domain.is_ascii() {
		true => domain.to_ascii_lowercase(),
		false => Host::parse(domain).map_or_else(|_| domain.to_owned(), |domain| domain.to_string()),
	};
	match host.strip_suffix(&domain) {
		Some(subdomain) if is_wildcard => subdomain.len() > 1 && subdomain.ends_with('.'),
		rest => !is_wildcard && rest == Some(""),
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
