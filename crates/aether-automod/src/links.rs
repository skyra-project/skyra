use std::{
	borrow::Cow,
	collections::{HashMap, HashSet},
	sync::LazyLock,
};

use regex::Regex;
use url::Host;

/// Written by `scripts/tlds.mjs`.
static TLDS: LazyLock<HashSet<&str>> = LazyLock::new(|| include_str!("../data/tlds.txt").lines().collect());

/// Browsers read a backslash as a slash, and skip extra ones.
static START: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(r"(?i-u)https?:[/\\]*|//[/\\]*|www\.").expect("a valid pattern"));

static PROTOCOL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i-u)https?:").expect("a valid pattern"));

static TARGET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i-u)^https?:[/\\]*").expect("a valid pattern"));

/// The protocol of a masked link's target.
static MASKED: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(r"(?i-u)^[\x00-\x1f]*https?\\?:").expect("a valid pattern"));

/// A backslash that Markdown removes from the target of a masked link.
static ESCAPE: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(r"\\([^0-9A-Za-z\s\x{feff}]|\x{85})").expect("a valid pattern"));

/// A link in a text.
pub struct Link {
	/// The hosts it may lead to, as browsers write them. There are several when
	/// that depends on how much of the text Discord takes as the link.
	pub hosts: Vec<String>,
	/// The hosts that the path belongs to. The others are before an `@`.
	pub destinations: Vec<String>,
	/// What follows the host. It may have text that is not part of the link.
	pub path: String,
	/// Whether it starts with `www.` instead of a protocol.
	is_bare: bool,
}

/// The most pieces of text to read as hosts in a message.
const MAXIMUM_READS: usize = 2000;

/// Whether the content links to a host that is not allowed, or has more links
/// than anyone needs.
pub fn has_blocked(content: &str, allowed: &[Box<str>]) -> bool {
	let Some(links) = find(content) else { return true };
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

/// The links in a text, without those inside the path of another. `None` when
/// there are too many.
pub fn find(content: &str) -> Option<Vec<Link>> {
	let content = &*clean(content);
	Reader { content, links: Vec::new(), known: HashMap::new(), openings: HashMap::new(), reads: 0 }.run()
}

/// The text without the characters that Markdown removes before it reads it.
pub fn clean(content: &str) -> Cow<'_, str> {
	if content.contains('\u{c}') { content.replace('\u{c}', "").into() } else { content.into() }
}

/// What JavaScript's `\s` matches.
pub fn is_space(c: char) -> bool {
	c.is_whitespace() && c != '\u{85}' || c == '\u{feff}'
}

struct Reader<'a> {
	content: &'a str,
	links: Vec<Link>,
	/// The host of each text that was read.
	known: HashMap<String, Option<String>>,
	/// Where the first of each of Markdown's marks is.
	openings: HashMap<&'static str, usize>,
	reads: usize,
}

impl<'a> Reader<'a> {
	fn is_full(&self) -> bool {
		self.reads > MAXIMUM_READS
	}

	fn run(mut self) -> Option<Vec<Link>> {
		let content = self.content;
		let is_end = |c| is_space(c) || c == '<';
		let mut offset = 0;
		for piece in content.split_inclusive(is_end) {
			self.read_word(piece.trim_end_matches(is_end), offset);
			offset += piece.len();
		}

		// Between brackets, a link can have characters that end it elsewhere.
		for (index, _) in content.match_indices('<') {
			let text = &content[index + 1..];
			if self.is_full() {
				break;
			}
			if starts_link(text) {
				self.read_target(&text[..text.find([' ', '>']).unwrap_or(text.len())]);
			}
		}
		for (index, _) in content.match_indices("](") {
			let text = content[index + 2..].trim_start_matches(is_end);
			if self.is_full() {
				break;
			}
			if MASKED.is_match(text) {
				// One without an end takes the rest of the message.
				let target = masked_target(text);
				self.reads += target.len() / 100;
				self.read_target(&ESCAPE.replace_all(target, "$1"));
			}
		}
		(!self.is_full()).then_some(self.links)
	}

	fn read_word(&mut self, word: &str, offset: usize) {
		let mut position = 0;
		while !self.is_full()
			&& let Some(start) = START.find_at(word, position)
		{
			let rest = &word[start.end()..];
			// The protocol may already be part of a text that was not a link.
			let slashes = start.start() + start.as_str().find(['/', '\\']).unwrap_or_default();
			let before = &word.as_bytes()[..slashes];
			let has_protocol = [&b"http:"[..], b"https:"].iter().any(|protocol| {
				before.len().checked_sub(protocol.len()).is_some_and(|at| before[at..].eq_ignore_ascii_case(protocol))
			});
			let link = self.read_link(start.as_str(), has_protocol, rest);
			position = start.end() + find_or_end(rest, |c| !is_host(c));
			let Some(link) = link else { continue };

			// Another link may follow the host directly.
			let authority = &rest[..rest.len() - link.path.len()];
			let host = authority.rsplit('@').next().unwrap_or_default();
			let text = host.trim_end_matches(|c: char| c.is_ascii_digit()).strip_suffix(':').unwrap_or(host);
			position = start.end() + authority.len() - host.len() + find_or_end(host, |c| !is_host(c));
			let whole = if link.is_bare { format!("www.{text}") } else { text.to_owned() };
			let is_whole = self.known.get(&whole).is_some_and(Option::is_some);
			let (is_bare, path) = (link.is_bare, link.path.clone());
			self.links.push(link);
			if path.is_empty() || text.ends_with('_') || !is_whole {
				continue;
			}

			// Discord takes everything up to a space as the path, but only of links
			// that start like this.
			let end = start.end() + authority.len();
			position = end + self.path_length(&path, offset + start.start());
			if is_bare || !matches!(start.as_str(), "http://" | "https://") {
				position = position.min(end + PROTOCOL.find(&path).map_or(path.len(), |protocol| protocol.start()));
			}
		}
	}

	/// Where the path of a link ends, which is before the Markdown that was open
	/// when the link started.
	fn path_length(&mut self, path: &str, link_start: usize) -> usize {
		for (index, _) in path.match_indices(['"', '*', '_', '`', '|', '~', ')', ']', '>']) {
			let text = &path[index..];
			let opening = match text.as_bytes() {
				[b'"', ..] => return index,
				[b'*', ..] => "*",
				[b'`', ..] => "`",
				[b')', ..] => "(",
				[b']', ..] => "[",
				[b'>', ..] => "<",
				[b'|', b'|', ..] => "||",
				[b'~', b'~', ..] => "~~",
				[b'_', ..] if !continues_word(&text[1..]) => "_",
				_ => continue,
			};
			let content = self.content;
			let first = *self.openings.entry(opening).or_insert_with(|| {
				let mut found = content.match_indices(opening).map(|(index, _)| index);
				let is_opening = |index: &usize| {
					opening != "*" || content[index + 1..].chars().next().is_some_and(|next| !is_space(next))
				};
				found.find(is_opening).unwrap_or(content.len())
			});
			if first < link_start {
				return index;
			}
		}
		path.len()
	}

	/// Reads the target of a link that Markdown marks.
	fn read_target(&mut self, target: &str) {
		let text = target.replace(is_removed, "");
		let text = text.trim_start_matches(|c| c <= ' ');
		if let Some(start) = TARGET.find(text)
			&& let Some(link) = self.read_link(start.as_str(), true, &text[start.end()..])
		{
			self.links.push(link);
		}
	}

	fn read_link(&mut self, start: &str, has_protocol: bool, rest: &str) -> Option<Link> {
		let (authority, path) = rest.split_at(rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len()));
		let is_bare = start.ends_with('.');

		let (mut hosts, mut destinations) = (Vec::new(), Vec::new());
		if is_bare {
			let text = &authority[..find_or_end(authority, |c| !is_host(c))];
			self.read_hosts(&format!("www.{text}"), false, &mut destinations);
			// A word can end in "www", so one label after it is not enough.
			destinations.retain(|host| host.split('.').count() > 2);
		} else {
			// What is before an `@` is a user name, unless the link ends before it.
			let (users, destination) =
				authority.rsplit_once('@').map_or((None, authority), |(users, destination)| (Some(users), destination));
			for part in users.into_iter().flat_map(|users| users.split('@')) {
				self.read_authority(part, has_protocol, &mut hosts);
			}
			self.read_authority(destination, has_protocol, &mut destinations);
		}
		for host in &destinations {
			add(&mut hosts, host);
		}
		(!hosts.is_empty()).then(|| Link { hosts, destinations, path: path.to_owned(), is_bare })
	}

	fn read_authority(&mut self, part: &str, has_protocol: bool, hosts: &mut Vec<String>) {
		if part.starts_with('[')
			&& let Some(end) = part.find(']')
		{
			self.read_host(&part[..=end], true, hosts);
			return;
		}

		// What follows a colon is a port or a password.
		let text = part.split(':').next().unwrap_or_default();
		let end = find_or_end(text, |c| !is_host(c));
		self.read_hosts(&text[..end], has_protocol, hosts);
		if !has_protocol {
			return;
		}

		// Browsers accept other symbols in a subdomain, so the text after one may be
		// the end of a longer host.
		let last = find_or_end(text, |c| c <= ' ' || matches!(c, '<' | '>' | '[' | ']' | '^' | '|' | '\u{7f}'));
		let mut position = end;
		while position < last {
			let symbol = position;
			position += 1;
			position += find_or_end(&text[position..last], |c| !is_host(c));
			let mut piece = &text[symbol..position];
			if !ends_host(&text[position..]) {
				// Otherwise, only an underscore can end the link before.
				let underscore = piece.rmatch_indices('_').find(|(index, _)| !continues_word(&piece[index + 1..]));
				piece = underscore.map_or("", |(index, _)| &piece[..index]);
			}
			if piece.len() > 1 {
				self.read_hosts(piece, false, hosts);
			}
		}
	}

	/// Adds the host of a text, and the ones before an underscore that can end a
	/// link in Markdown.
	fn read_hosts(&mut self, text: &str, is_number_allowed: bool, hosts: &mut Vec<String>) {
		if text.is_empty() {
			return;
		}
		self.reads += 1;
		let italic = text.match_indices('_').map(|(index, _)| index).find(|index| {
			text[index + 1..].chars().next().is_some_and(|next| next != '_' && !next.is_ascii_alphanumeric())
		});
		for end in [Some(text.len()), text.find("__"), italic].into_iter().flatten() {
			let whole = &text[..end];
			// Other text may follow the host without a space, and Latin letters are
			// part of the same word.
			let letters = &whole[..find_or_end(whole, |c| !c.is_ascii() && !c.is_alphanumeric() && !is_full_stop(c))];
			let latin = &whole[..find_or_end(whole, |c| !matches!(c, '\0'..'\u{250}' | '\u{1e00}'..'\u{1f00}'))];
			let _ = [whole, letters, latin].into_iter().any(|text| self.read_host(text, is_number_allowed, hosts));
		}
	}

	/// Adds the host of a text as a browser reads it, if it can exist.
	fn read_host(&mut self, text: &str, is_number_allowed: bool, hosts: &mut Vec<String>) -> bool {
		if !self.known.contains_key(text) {
			self.known.insert(text.to_owned(), host(text));
		}
		let Some(Some(host)) = self.known.get(text) else { return false };
		// Any number is an address, so `//2` is only one with a protocol.
		let is_number = host.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.');
		if is_number && !is_number_allowed && !text.starts_with(&**host) {
			return false;
		}
		add(hosts, host);
		true
	}
}

fn add(hosts: &mut Vec<String>, host: &str) {
	if !hosts.iter().any(|known| known == host) {
		hosts.push(host.to_owned());
	}
}

fn find_or_end(text: &str, is_match: impl Fn(char) -> bool) -> usize {
	text.find(is_match).unwrap_or(text.len())
}

/// Whether an underscore before this text is inside a word.
fn continues_word(text: &str) -> bool {
	text.starts_with(|c: char| c.is_ascii_alphanumeric())
}

/// Browsers remove these from any part of a link.
fn is_removed(c: char) -> bool {
	matches!(c, '\t' | '\n' | '\r')
}

/// Whether a link starts after a bracket.
fn starts_link(text: &str) -> bool {
	let text = text.trim_start_matches(|c| c < ' ');
	let mut start = text.chars().filter(|c| !is_removed(*c));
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

fn is_host(c: char) -> bool {
	!c.is_ascii() || c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '%')
}

/// Whether a host can end before this text. After any other symbol, it goes on.
fn ends_host(text: &str) -> bool {
	text.is_empty()
		|| text.starts_with(['"', '\'', '*', '`', ')', ']', '>', ',', ';'])
		|| text.starts_with("||")
		|| text.starts_with("~~")
}

/// Browsers read these as full stops.
fn is_full_stop(c: char) -> bool {
	matches!(c, '\u{3002}' | '\u{ff0e}' | '\u{ff61}')
}

/// The host as a browser reads it, if it can exist.
fn host(text: &str) -> Option<String> {
	// Without the symbols, an accent that follows has nothing to be on.
	let trimmed = text.trim_matches(['.', '-', '_']);
	let domain = match Host::parse(trimmed).or_else(|_| Host::parse(text)).ok()? {
		Host::Domain(domain) => domain,
		address => return Some(address.to_string()),
	};
	let domain = domain.trim_matches('.');
	if domain == "localhost" {
		return Some(domain.to_owned());
	}
	let mut labels = domain.rsplit('.');
	let has_tld = labels.next().is_some_and(|label| TLDS.contains(label));
	// Only subdomains can have symbols.
	let is_name = |label: &str| label.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
	let exists = has_tld && labels.next().is_some_and(is_name) && domain.split('.').all(|label| !label.is_empty());
	exists.then(|| domain.to_owned())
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
		let domain = Host::parse(domain).map_or_else(|_| domain.to_ascii_lowercase(), |domain| domain.to_string());
		Self { domain: domain.trim_matches('.').to_owned(), is_wildcard }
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
