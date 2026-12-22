//! Everything Skyra writes. The features pass what happened, and never build a
//! message themselves.
//!
//! Logs and lists are cards. What has to notify someone is plain text, because
//! phones show an empty notification for a card.

pub mod automod;
pub mod commands;
pub mod moderation;
pub mod roles;
pub mod settings;

use time::{Duration, OffsetDateTime};
use twilight_model::{
	channel::message::{
		Component,
		component::{Container, MediaGallery, MediaGalleryItem, TextDisplay, UnfurledMediaItem},
	},
	id::{Id, marker::UserMarker},
};

/// What the colour of a card says. Its first words always say it too.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tone {
	/// Something was removed.
	Red = 0xf4_43_36,
	/// Something to look at.
	Amber = 0xff_c1_07,
	/// Something was given back or lifted.
	Green = 0x4c_af_50,
	/// An answer.
	Blue = 0x1e_88_e5,
}

/// The most characters in the texts of a card. Discord counts UTF-16 units.
const MAXIMUM_CARD: usize = 4000;
/// The most that twilight lets a single text have.
const MAXIMUM_TEXT: usize = 2000;

/// A headline with the event and the person, what it is about, and a small last
/// line.
#[derive(Clone, Debug)]
pub struct Card {
	pub tone: Tone,
	pub headline: String,
	/// Written by Skyra.
	pub facts: Vec<String>,
	/// Written by someone else.
	pub quote: Option<String>,
	/// The name of an image that is attached to the message.
	pub image: Option<String>,
	pub footer: String,
}

impl Card {
	pub fn build(self) -> Vec<Component> {
		let facts = self.facts.join("\n");
		let footer = format!("-# {}", self.footer);
		let mut texts = vec![self.headline];
		if !facts.is_empty() {
			texts.push(facts);
		}
		if let Some(quote) = self.quote.filter(|quote| !quote.trim().is_empty()) {
			const MARK: &str = ">>> ";
			let used = texts.iter().map(|text| length(text)).sum::<usize>() + length(&footer);
			let quote = shorten(&quote, MAXIMUM_CARD - used - 3 * MARK.len());
			texts.extend(split(&quote, MAXIMUM_TEXT - MARK.len()).map(|part| format!("{MARK}{part}")));
		}
		let mut components = texts.into_iter().map(text).collect::<Vec<_>>();
		if let Some(name) = self.image {
			let media = UnfurledMediaItem {
				content_type: None,
				height: None,
				proxy_url: None,
				url: format!("attachment://{name}"),
				width: None,
			};
			let items = vec![MediaGalleryItem { description: None, media, spoiler: None }];
			components.push(Component::MediaGallery(MediaGallery { id: None, items }));
		}
		components.push(text(footer));
		card(self.tone, components)
	}
}

fn text(content: String) -> Component {
	Component::TextDisplay(TextDisplay { content, id: None })
}

fn card(tone: Tone, components: Vec<Component>) -> Vec<Component> {
	vec![Component::Container(Container { accent_color: Some(Some(tone as u32)), components, id: None, spoiler: None })]
}

/// A user with their ID, which always directly follows them. The name is text,
/// as the mention of someone who left often shows a bare number.
pub fn person(name: &str, id: Id<UserMarker>) -> String {
	// The space keeps both on one line.
	format!("{}\u{A0}(`{id}`)", escape(name))
}

/// A moderator with their ID.
pub fn moderator(id: Id<UserMarker>) -> String {
	format!("<@{id}>\u{A0}(`{id}`)")
}

/// A quote in plain text, so that text can follow it.
fn quoted(text: &str) -> String {
	text.lines().map(|line| format!("> {line}")).collect::<Vec<_>>().join("\n")
}

/// Shows a name as it is.
fn escape(name: &str) -> String {
	let mut escaped = String::with_capacity(name.len());
	for c in name.chars() {
		if matches!(c, '\\' | '*' | '_' | '~' | '`' | '|' | '<' | '>' | '[' | ']' | '(' | ')' | '#' | '-' | ':' | '@') {
			escaped.push('\\');
		}
		escaped.push(c);
	}
	escaped
}

fn at(time: OffsetDateTime, style: char) -> String {
	format!("<t:{}:{style}>", time.unix_timestamp())
}

/// The two largest units, such as `1 day 2 hours`.
fn duration(length: Duration) -> String {
	const UNITS: [(&str, i64); 5] =
		[("year", 31_536_000), ("day", 86_400), ("hour", 3600), ("minute", 60), ("second", 1)];

	let mut rest = length.whole_seconds();
	let mut parts = Vec::new();
	for (unit, seconds) in UNITS {
		let count = rest / seconds;
		rest %= seconds;
		if count > 0 {
			parts.push(format!("{count} {unit}{}", if count == 1 { "" } else { "s" }));
		}
	}
	parts.truncate(2);
	if parts.is_empty() { "less than a second".to_owned() } else { parts.join(" ") }
}

fn length(text: &str) -> usize {
	text.encode_utf16().count()
}

/// Cuts a text to a number of UTF-16 units.
pub fn shorten(text: &str, maximum: usize) -> String {
	if length(text) <= maximum {
		return text.to_owned();
	}
	let (start, _) = split_at(text, maximum - 1);
	format!("{start}…")
}

fn split(mut text: &str, maximum: usize) -> impl Iterator<Item = &str> {
	std::iter::from_fn(move || {
		let (part, rest) = split_at(text, maximum);
		text = rest;
		(!part.is_empty()).then_some(part)
	})
}

/// The start of a text that has at most this many UTF-16 units, and the rest.
fn split_at(text: &str, maximum: usize) -> (&str, &str) {
	let mut units = 0;
	let end = text.char_indices().find(|(_, c)| {
		units += c.len_utf16();
		units > maximum
	});
	text.split_at(end.map_or(text.len(), |(index, _)| index))
}
