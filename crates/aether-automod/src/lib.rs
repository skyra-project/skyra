//! Decides which messages and reactions break a guild's automod rules. It does
//! no I/O: the caller builds the views, resolves invites and applies the
//! results.

mod filters;
mod invites;
mod links;
mod rule;
mod state;
mod words;

use std::ops::Range;

use aether_db::GuildSettings;
use bitflags::bitflags;
pub use filters::replace;
pub use invites::{Invite, InviteTarget};
pub use state::Automod;
use twilight_model::id::{
	Id,
	marker::{ChannelMarker, MessageMarker, RoleMarker, UserMarker},
};
pub use words::{WordProblem, check_word, is_same_word};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum Filter {
	Attachments,
	Capitals,
	Emojis,
	Invites,
	Links,
	Mentions,
	Messages,
	Newlines,
	Reactions,
	Spoilers,
	Words,
}

/// Who did it and where, which every rule looks at first.
#[derive(Clone, Copy, Debug)]
pub struct Source<'a> {
	pub author: Id<UserMarker>,
	/// The author's roles.
	pub roles: &'a [Id<RoleMarker>],
	pub channel: Id<ChannelMarker>,
}

/// A message of a member who is neither a bot nor a moderator.
#[derive(Clone, Copy, Debug)]
pub struct Message<'a> {
	pub id: Id<MessageMarker>,
	pub source: Source<'a>,
	/// For a forward, the content of the forwarded message. A forward has none
	/// of its own.
	pub content: &'a str,
	/// The first description or field of the embeds.
	pub embed: Option<&'a str>,
	pub attachments: usize,
	pub mentions: Mentions,
	/// Whether this is an edit. Embeds that Discord adds to a link are not.
	pub edited: bool,
}

impl<'a> Message<'a> {
	fn text(&self) -> Option<&'a str> {
		if self.content.is_empty() { self.embed } else { Some(self.content) }
	}
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Mentions {
	/// Without bots and the author.
	pub users: u32,
	pub roles: u32,
	pub everyone: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Report {
	pub infractions: Vec<Infraction>,
	/// The word list took too long to match, so its filter let the message
	/// through.
	pub words_timed_out: bool,
}

/// What a filter found, and what the guild wants done about it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Infraction {
	pub filter: Filter,
	pub soft: SoftAction,
	pub hard: Option<HardAction>,
	/// The byte ranges of the message's text that matched a word.
	pub words: Vec<Range<usize>>,
}

bitflags! {
	/// What happens on every match.
	#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
	pub struct SoftAction: u8 {
		const DELETE = 1;
		const LOG = 1 << 1;
		const ALERT = 1 << 2;
	}
}

/// What happens when a member reaches the threshold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HardAction {
	pub punishment: Punishment,
	/// In milliseconds.
	pub duration: Option<i64>,
	/// `None` when the rule has no threshold.
	pub threshold: Option<Threshold>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Threshold {
	pub points: u32,
	pub maximum: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Punishment {
	Warning,
	Kick,
	Mute,
	Softban,
	Ban,
	Timeout,
}

/// Whether a text has an invite to a server.
pub fn has_invite(content: &str) -> bool {
	!invites::find(content, &[]).is_empty()
}

/// Whether a text has a link.
pub fn has_link(content: &str) -> bool {
	links::find(content).is_none_or(|links| !links.is_empty())
}

/// Whether any filter reads the guild's messages. When none does, the caller
/// can skip building a [`Message`].
pub fn reads_messages(settings: &GuildSettings) -> bool {
	settings.no_mention_spam_enabled
		|| rule::MESSAGE_FILTERS.iter().any(|filter| rule::Rule::of(settings, *filter).enabled)
}
