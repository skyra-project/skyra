use std::{collections::HashSet, net::Ipv4Addr, sync::LazyLock};

/// Written by `scripts/tlds.mjs`.
static TLDS: LazyLock<HashSet<&str>> = LazyLock::new(|| include_str!("../data/tlds.txt").lines().collect());

/// Whether the content links to a host that is not allowed.
pub fn has_blocked(content: &str, allowed: &[Box<str>]) -> bool {
	hosts(content).any(|host| !is_discord(&host) && !allowed.iter().any(|entry| allows(entry, &host)))
}

/// `*.example.com` allows the subdomains of `example.com`, and any other entry
/// only itself.
fn allows(entry: &str, host: &str) -> bool {
	let entry = entry.to_lowercase();
	match entry.strip_prefix('*') {
		Some(suffix) if suffix.starts_with('.') => host.len() > suffix.len() && host.ends_with(suffix),
		_ => entry == host,
	}
}

/// Discord's own domains, with at most one subdomain.
fn is_discord(host: &str) -> bool {
	["discord.com", "discordapp.com", "discord.gg"].iter().any(|domain| {
		host.strip_suffix(domain).is_some_and(|rest| {
			rest.is_empty() || rest.strip_suffix('.').is_some_and(|subdomain| !subdomain.contains('.'))
		})
	})
}

/// The hosts of the links in a text, in lower case.
fn hosts(content: &str) -> impl Iterator<Item = String> {
	let mut rest = content;
	std::iter::from_fn(move || {
		loop {
			let (start, prefix) = next_link(rest)?;
			// Browsers read a backslash as a slash, and skip extra ones.
			let link = rest[start + prefix..].trim_start_matches(['/', '\\']);
			let end = link.find(|c: char| c.is_whitespace() || "/?#\\\"<>()[]|`*".contains(c)).unwrap_or(link.len());
			// The path is read too, as it may have a link of its own.
			rest = &link[end..];
			// What is before an `@` is a user name, unless there is no host after it,
			// as in `https://example.com,@everyone`.
			if let Some(host) = link[..end].rsplit('@').find_map(host) {
				return Some(host);
			}
		}
	})
}

/// Where the next `//` or `www.` is, and its length.
fn next_link(text: &str) -> Option<(usize, usize)> {
	let slashes = text.find("//").map(|index| (index, 2));
	let www =
		text.as_bytes().windows(4).position(|window| window.eq_ignore_ascii_case(b"www.")).map(|index| (index, 4));
	match (slashes, www) {
		(Some(slashes), Some(www)) => Some(slashes.min(www)),
		(slashes, www) => slashes.or(www),
	}
}

/// The host of `host:port`, if its top-level domain exists.
fn host(address: &str) -> Option<String> {
	let host = address.split(':').next()?;
	// Browsers read these as full stops.
	let host = host.replace(['\u{3002}', '\u{ff0e}', '\u{ff61}'], ".").to_lowercase();
	let end = host.find(|c: char| !is_host(c)).unwrap_or(host.len());
	let host = host[..end].trim_end_matches(['.', '-', '_']);

	let has_tld = host.rsplit_once('.').is_some_and(|(_, tld)| TLDS.contains(tld));
	let exists = host == "localhost" || has_tld || host.parse::<Ipv4Addr>().is_ok();
	(exists && host.split('.').all(|label| !label.is_empty())).then(|| host.to_owned())
}

fn is_host(c: char) -> bool {
	c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') || c > '\u{a0}'
}
