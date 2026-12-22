use aether_automod::{Filter, Infraction, Threshold};
use twilight_model::{
	channel::message::Component,
	id::{
		Id,
		marker::{ChannelMarker, UserMarker},
	},
};

use super::{Card, Tone, person};

/// What the member is told in the channel, by a message that mentions them.
pub fn alert(user: Id<UserMarker>, infractions: &[&Infraction]) -> String {
	let lines = infractions.iter().map(|infraction| match infraction.filter {
		Filter::Attachments => "attachments are not allowed here.",
		Filter::Capitals => "please don't write in capitals.",
		Filter::Invites => "invite links are not allowed here.",
		Filter::Links => "that link is not allowed here.",
		Filter::Mentions if infraction.hard.is_some() => "you mentioned too many people.",
		Filter::Mentions => "please stop mentioning people. You are about to be banned for it.",
		Filter::Messages => "please don't repeat the same message.",
		Filter::Newlines => "please send shorter messages.",
		Filter::Reactions => "that reaction is not allowed here.",
		Filter::Words => "that word is not allowed here.",
	});
	lines.map(|line| format!("<@{user}>, {line}")).collect::<Vec<_>>().join("\n")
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
		Filter::Invites => "invite filter",
		Filter::Links => "link filter",
		Filter::Mentions => "mention spam",
		Filter::Messages => "repeated message filter",
		Filter::Newlines => "line filter",
		Filter::Reactions => "reaction filter",
		Filter::Words => "word filter",
	}
}
