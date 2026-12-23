//! The answers of `/prune`, `/slowmode` and `/dehoist`.

use time::Duration;
use twilight_model::{
	id::{
		Id,
		marker::{ChannelMarker, MessageMarker},
	},
	user::User,
};

use super::{
	commands::{TICK, refusal},
	duration,
};

/// The reason in the audit log.
pub fn reason(what: &str, user: &User) -> String {
	format!("{what} by {} ({})", user.name, user.id)
}

fn count(count: usize, what: &str) -> String {
	format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}

/// Why the search for messages ended.
#[derive(Clone, Copy, Debug)]
pub enum Pruned {
	/// There are as many as someone wanted.
	Enough,
	/// There are no more messages that Skyra can delete.
	All,
	/// Skyra read this many, and would continue with this option and message.
	Checked(usize, &'static str, Id<MessageMarker>),
}

pub fn before_and_after() -> String {
	refusal("I can't use both `before` and `after`.", "Choose one of them.")
}

pub fn not_a_message() -> String {
	refusal("That isn't the link or ID of a message.", "Right-click a message and choose Copy Message Link.")
}

pub fn other_channel() -> String {
	refusal("That message is in another channel.", "Use the command there.")
}

pub fn pruned(deleted: usize, end: Pruned) -> String {
	let rest = match end {
		Pruned::Enough => return format!("{TICK} Deleted {}.", count(deleted, "message")),
		Pruned::All => "I found no others that match and are less than 14 days old.".to_owned(),
		Pruned::Checked(read, option, last) => {
			format!("I stopped after reading {read} messages. To continue there, use `{option}` with `{last}`.")
		}
	};
	if deleted == 0 {
		let problem = "I found no messages to delete.";
		return refusal(
			problem,
			match end {
				Pruned::Checked(..) => &rest,
				_ => "They have to match your options and be less than 14 days old.",
			},
		);
	}
	format!("{TICK} Deleted {}.\n-# {rest}", count(deleted, "message"))
}

pub fn no_slowmode() -> String {
	refusal("That channel can't have a slowmode.", "Choose a text, voice, stage, forum or media channel.")
}

pub fn slowmode(channel: Id<ChannelMarker>, length: Duration) -> String {
	if length.is_zero() {
		return format!("{TICK} <#{channel}> no longer has a slowmode.");
	}
	format!("{TICK} Members can now send a message every {} in <#{channel}>.", duration(length))
}

pub const DEHOISTING: &str = "I'm reading the names of the members…";

pub fn already_dehoisting() -> String {
	refusal("I'm already renaming the members of this server.", "Wait until that is done.")
}

pub fn needs_manage_nicknames() -> String {
	refusal(
		"I need the **Manage Nicknames** permission for that.",
		"Give it to my role in Server Settings > Roles, then try again.",
	)
}

pub fn dehoisting(done: usize, total: usize) -> String {
	format!("I've renamed {done} of {}…", count(total, "member"))
}

/// The last thing to say when it takes longer than Discord accepts answers.
pub fn still_dehoisting(done: usize, total: usize) -> String {
	format!(
		"{TICK} I've renamed {done} of {}, and I'm going on with the rest.\n-# Discord doesn't let me change this message any \
		longer.",
		count(total, "member")
	)
}

/// `left` were not reached, because Skyra restarts.
/// `above` have a name to change too, but Skyra or whoever used the command
/// cannot change it.
pub fn dehoisted(renamed: usize, failed: usize, left: usize, above: usize) -> String {
	let mut lines = vec![if renamed + failed + left == 0 {
		format!("{TICK} No member has a name that I can move down.")
	} else {
		format!("{TICK} Renamed {}.", count(renamed, "member"))
	}];
	if failed > 0 {
		lines.push(format!("-# Discord didn't let me rename {failed} more."));
	}
	if left > 0 {
		lines.push(format!("-# I'm restarting, so I didn't get to {left} more. Use the command again for them."));
	}
	if above > 0 {
		lines.push(format!("-# I left out {}, whose roles aren't below both yours and mine.", count(above, "member")));
	}
	lines.join("\n")
}
