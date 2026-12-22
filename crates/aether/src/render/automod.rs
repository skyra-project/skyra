use aether_automod::{Filter, Infraction, Threshold};
use aether_db::settings::Kind;
use serde_json::Value;
use time::Duration;
use twilight_model::{
	channel::message::Component,
	id::{
		Id,
		marker::{ChannelMarker, UserMarker},
	},
};

use super::{
	Card, Tone,
	commands::{TICK, refusal},
	duration, escape, person,
	settings::{HARD_ACTIONS, show, soft_action},
	shorten,
};

/// What the member is told in the channel, by a message that mentions them.
pub fn alert(user: Id<UserMarker>, infractions: &[&Infraction]) -> String {
	let lines = infractions.iter().map(|infraction| match infraction.filter {
		Filter::Attachments => "attachments are not allowed here.",
		Filter::Capitals => "please don't write in capitals.",
		Filter::Emojis => "please use fewer emojis.",
		Filter::Invites => "invite links are not allowed here.",
		Filter::Links => "that link is not allowed here.",
		Filter::Mentions if infraction.hard.is_some() => "you mentioned too many people.",
		Filter::Mentions => "please stop mentioning people. You are about to be banned for it.",
		Filter::Messages => "please don't repeat the same message.",
		Filter::Newlines => "please send shorter messages.",
		Filter::Reactions => "that reaction is not allowed here.",
		Filter::Spoilers => "please use fewer spoilers.",
		Filter::Words => "that word is not allowed here.",
	});
	lines.map(|line| format!("<@{user}>, {line}")).collect::<Vec<_>>().join("\n")
}

/// Gives a member the text of a deleted message.
pub fn returned(guild: &str, text: &str) -> String {
	let text = shorten(text, 1700).replace("```", "`\u{200B}``");
	format!(
		"Your message in **{}** was deleted. Here is its text, so you can change it:\n```\n{text}\n```",
		escape(guild)
	)
}

/// The settings of a filter.
pub struct Shown<'a> {
	pub title: &'a str,
	/// The end of the name of its command.
	pub command: &'a str,
	pub is_enabled: bool,
	pub soft_action: i64,
	pub hard_action: i64,
	pub duration: Option<Duration>,
	pub threshold: i64,
	pub period: Duration,
	/// Only of the word filter.
	pub words: Option<&'a Value>,
}

pub fn filter(filter: &Shown, is_changed: bool) -> Vec<Component> {
	let state = if filter.is_enabled { "on" } else { "off" };
	let saved = if is_changed { format!("{TICK} ") } else { String::new() };
	let duration_of = |duration: Option<Duration>| duration.filter(|duration| duration.is_positive());
	let mut facts = vec![format!("When it finds something: {}", soft_action(filter.soft_action))];
	facts.push(match usize::try_from(filter.hard_action).ok().and_then(|number| HARD_ACTIONS.get(number)) {
		None | Some(&"nothing") => "Punishment: none".to_owned(),
		Some(name) => {
			let has_length = !matches!(*name, "kick" | "softban");
			let length =
				duration_of(filter.duration).filter(|_| has_length).map(|length| format!(" for {}", duration(length)));
			let when = match (filter.threshold, duration_of(Some(filter.period))) {
				(0, _) | (_, None) => "every time".to_owned(),
				(threshold, Some(period)) => format!("after {threshold} in {}", duration(period)),
			};
			format!("Punishment: {name}{}, {when}", length.unwrap_or_default())
		}
	});
	if let Some(words) = filter.words {
		facts.push(format!("Words: {}", show(Kind::Word, words, 1500)));
	}
	let tone = if filter.is_enabled { Tone::Green } else { Tone::Red };
	Card {
		facts,
		footer: format!("Change it with `/automod-{} edit`. `/conf` has the rest of its settings.", filter.command),
		..Card::new(tone, format!("{saved}**{}** · {state}", filter.title))
	}
	.build()
}

pub fn nothing_to_change() -> String {
	refusal("There is nothing to change.", "Choose at least one of the options.")
}

pub fn word_exists(word: &str) -> String {
	refusal(&format!("**{}** is already blocked.", escape(word)), "")
}

pub fn word_unknown(word: &str) -> String {
	refusal(&format!("**{}** isn't blocked.", escape(word)), "")
}

/// What a member did against the filters.
#[derive(Clone, Copy, Debug)]
pub struct Offence<'a> {
	pub user: Id<UserMarker>,
	pub username: &'a str,
	pub channel: Id<ChannelMarker>,
	/// Links to the message.
	pub link: &'a str,
	/// What the member wrote, or the emoji they reacted with.
	pub content: &'a str,
	pub deleted: bool,
}

/// The message about infractions in the moderation log.
pub fn log(offence: Offence, infractions: &[&Infraction]) -> Vec<Component> {
	let filters = infractions.iter().map(|infraction| name(infraction.filter)).collect::<Vec<_>>().join(", ");
	let what = match (infractions, offence.deleted) {
		([Infraction { filter: Filter::Reactions, .. }], true) => "Reaction removed",
		([Infraction { filter: Filter::Reactions, .. }], false) => "Reaction flagged",
		(_, true) => "Message deleted",
		(_, false) => "Message flagged",
	};
	let tone = if offence.deleted { Tone::Red } else { Tone::Amber };
	let headline = format!("**{what}** · {} in <#{}>", person(offence.username, offence.user), offence.channel);
	Card {
		quote: Some(offence.content.to_owned()),
		footer: format!(
			"Automod: {filters} · [{}]({})",
			if offence.deleted { "Jump to where it was" } else { "Jump to message" },
			offence.link
		),
		..Card::new(tone, headline)
	}
	.build()
}

/// Why a message is deleted from a channel that is only for media.
pub const MEDIA_ONLY: &str = "Only images, videos and audio files are allowed in this channel.";

/// The reason of a case that automod creates.
pub fn reason(filter: Filter, threshold: Option<Threshold>) -> String {
	let filter = name(filter);
	match threshold {
		None => format!("Automod: {filter}"),
		Some(Threshold { points, maximum }) if filter == name(Filter::Mentions) => {
			format!("Automod: {filter}, {points} points of the {maximum} allowed")
		}
		Some(Threshold { points, maximum }) => format!("Automod: {filter}, {points} of {maximum} infractions"),
	}
}

/// The reason of a mute whose duration nobody chose.
pub fn without_duration(reason: &str) -> String {
	format!("{reason}\nThe mute of this filter has no duration, so I used 28 days. Please choose one in my settings.")
}

fn name(filter: Filter) -> &'static str {
	match filter {
		Filter::Attachments => "attachment filter",
		Filter::Capitals => "capitals filter",
		Filter::Emojis => "emoji filter",
		Filter::Invites => "invite filter",
		Filter::Links => "link filter",
		Filter::Mentions => "mention spam",
		Filter::Messages => "repeated message filter",
		Filter::Newlines => "line filter",
		Filter::Reactions => "reaction filter",
		Filter::Spoilers => "spoiler filter",
		Filter::Words => "word filter",
	}
}
