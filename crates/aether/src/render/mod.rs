//! Everything Skyra writes. The features pass what happened, and never build a
//! message themselves.
//!
//! Logs and lists are cards. What has to notify someone is plain text, because
//! phones show an empty notification for a card.

pub mod automod;
pub mod commands;
pub mod info;
pub mod lockdown;
pub mod logs;
pub mod moderation;
mod permissions;
pub mod roles;
pub mod settings;
pub mod tools;
pub mod twitch;

use time::{Duration, OffsetDateTime};
use twilight_model::{
	channel::message::{
		Component,
		component::{
			Container, FileDisplay, MediaGallery, MediaGalleryItem, Section, TextDisplay, Thumbnail, UnfurledMediaItem,
		},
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
	/// An answer, or something that changed.
	Blue = 0x1e_88_e5,
}

/// The most characters in the texts of a card. Discord counts UTF-16 units.
const MAXIMUM_CARD: usize = 4000;
/// The most that twilight lets a single text have.
const MAXIMUM_TEXT: usize = 2000;
/// The most components that a message can have, also inside others.
const MAXIMUM_COMPONENTS: usize = 40;
/// The most texts beside a thumbnail.
const MAXIMUM_SECTION: usize = 3;
/// The most images in a gallery.
const MAXIMUM_MEDIA: usize = 10;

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
	/// The address of a small image beside the headline.
	pub thumbnail: Option<String>,
	pub media: Vec<Media>,
	/// The name of a file that is attached to the message.
	pub file: Option<String>,
	/// What the card is about, if it cannot show all of it. The sender attaches it.
	pub whole: Option<String>,
	pub footer: String,
}

/// An image or a video.
#[derive(Clone, Debug)]
pub struct Media {
	pub url: String,
	pub is_spoiler: bool,
}

impl Media {
	/// One that is attached to the message.
	pub fn attached(name: &str) -> Self {
		Self { url: format!("attachment://{name}"), is_spoiler: false }
	}

	fn into_item(self) -> MediaGalleryItem {
		MediaGalleryItem { description: None, media: unfurled(self.url), spoiler: self.is_spoiler.then_some(true) }
	}
}

impl Card {
	pub fn new(tone: Tone, headline: String) -> Self {
		Self {
			tone,
			headline,
			facts: vec![],
			quote: None,
			thumbnail: None,
			media: vec![],
			file: None,
			whole: None,
			footer: String::new(),
		}
	}

	/// Whether a quote may have to be cut. The footer gets longer when it is sent.
	pub fn is_long(&self) -> bool {
		let facts = self.facts.iter().map(|fact| length(fact) + 1).sum::<usize>().min(MAXIMUM_TEXT);
		let others = length(&self.headline) + facts + length(&self.footer) + 200;
		self.quote.as_deref().is_some_and(|quote| length(quote) + others > MAXIMUM_CARD)
	}

	pub fn build(self) -> Vec<Component> {
		let facts = shorten(&self.facts.join("\n"), MAXIMUM_TEXT);
		let footer = format!("-# {}", self.footer);
		let mut texts = vec![self.headline];
		if !facts.is_empty() {
			texts.push(facts);
		}
		if let Some(quote) = self.quote.filter(|quote| !quote.trim().is_empty()) {
			const MARK: &str = ">>> ";
			let used = texts.iter().map(|text| length(text)).sum::<usize>() + length(&footer);
			let quote = shorten(&quote, MAXIMUM_CARD.saturating_sub(used + 3 * MARK.len()).max(1));
			texts.extend(split(&quote, MAXIMUM_TEXT - MARK.len()).map(|part| format!("{MARK}{part}")));
		}
		let mut components = texts.into_iter().map(text).collect::<Vec<_>>();
		if let Some(url) = self.thumbnail {
			let thumbnail = Thumbnail { description: None, id: None, media: unfurled(url), spoiler: None };
			let accessory = Box::new(Component::Thumbnail(thumbnail));
			let rest = components.split_off(components.len().min(MAXIMUM_SECTION));
			components = vec![Component::Section(Section { accessory, components, id: None })];
			components.extend(rest);
		}
		if !self.media.is_empty() {
			let items = self.media.into_iter().take(MAXIMUM_MEDIA).map(Media::into_item).collect();
			components.push(Component::MediaGallery(MediaGallery { id: None, items }));
		}
		if let Some(name) = self.file {
			let file = unfurled(format!("attachment://{name}"));
			components.push(Component::File(FileDisplay { file, id: None, spoiler: None }));
		}
		components.push(text(footer));
		card(self.tone, components)
	}
}

/// Whether these fit in one message.
pub fn fit(cards: &[Component]) -> bool {
	let (count, texts) = weigh(cards);
	count <= MAXIMUM_COMPONENTS && texts <= MAXIMUM_CARD
}

/// How many components there are, and how long their texts are.
fn weigh(components: &[Component]) -> (usize, usize) {
	components.iter().fold((0, 0), |(count, texts), component| {
		let (inner_count, inner_texts) = match component {
			Component::Container(container) => weigh(&container.components),
			Component::Section(section) => {
				let (count, texts) = weigh(&section.components);
				(count + 1, texts)
			}
			Component::TextDisplay(text) => (0, length(&text.content)),
			_ => (0, 0),
		};
		(count + 1 + inner_count, texts + inner_texts)
	})
}

fn unfurled(url: String) -> UnfurledMediaItem {
	UnfurledMediaItem { content_type: None, height: None, proxy_url: None, url, width: None }
}

fn text(content: String) -> Component {
	Component::TextDisplay(TextDisplay { content, id: None })
}

/// Plain text for a message that is a card already.
pub fn plain_card(content: String) -> Vec<Component> {
	vec![text(content)]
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
