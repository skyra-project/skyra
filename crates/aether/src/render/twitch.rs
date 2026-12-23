//! The posts about streams on Twitch, and the answers of `/twitch`.

use std::collections::HashMap;

use aether_db::{StreamEvent, StreamNotification};
use time::OffsetDateTime;
use twilight_model::{
	channel::message::Component,
	id::{Id, marker::ChannelMarker},
};

use super::{
	MAXIMUM_TEXT, Tone, at, card,
	commands::{TICK, refusal},
	escape, length, shorten, text,
};
use crate::twitch::{Stream, Streamer};

/// Written by the server. The rest is the name of the streamer, and what they
/// wrote.
pub fn started(message: Option<&str>, name: &str, login: &str, stream: Option<&Stream>) -> String {
	let mut lines = vec![message.map_or_else(|| format!("**{}** is live on Twitch!", escape(name)), ToOwned::to_owned)];
	if let Some(Stream { title, game_name }) = stream {
		let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
		if !title.is_empty() {
			lines.push(format!("> {}", inert(&shorten(&title, 300))));
		}
		if !game_name.is_empty() {
			lines.push(format!("> Playing **{}**", escape(game_name)));
		}
	}
	lines.push(format!("https://www.twitch.tv/{login}"));
	lines.join("\n")
}

/// Streamers choose their titles, and these must not mention anyone or show an
/// invite in the server.
fn inert(text: &str) -> String {
	let mut inert = escape(text);
	for part in ["@", ".", "/"] {
		inert = inert.replace(part, &format!("{part}\u{200B}"));
	}
	inert
}

pub fn ended(message: Option<&str>, name: &str, now: OffsetDateTime) -> String {
	let ended = format!("**{}** ended their stream {}.", escape(name), at(now, 'R'));
	match message {
		Some(message) => format!("{message}\n-# {ended}"),
		None => ended,
	}
}

fn when(event: StreamEvent) -> &'static str {
	match event {
		StreamEvent::Started => "starts a stream",
		StreamEvent::Ended => "ends a stream",
	}
}

pub fn added(name: &str, channel: Id<ChannelMarker>, event: StreamEvent) -> String {
	format!("{TICK} I'll post in <#{channel}> when **{}** {}.", escape(name), when(event))
}

/// `text` with what Skyra cannot do about its mentions.
pub fn without_ping(text: &str) -> String {
	format!(
		"{text}\n-# I can't notify everyone your message mentions. For that, I need the **Mention Everyone** permission there."
	)
}

pub fn removed(name: &str, channel: Id<ChannelMarker>, event: StreamEvent) -> String {
	format!("{TICK} I'll no longer post in <#{channel}> when **{}** {}.", escape(name), when(event))
}

pub fn reset(count: u64) -> String {
	format!("{TICK} Removed {count} notification{}.", if count == 1 { "" } else { "s" })
}

pub fn exists(name: &str, channel: Id<ChannelMarker>, event: StreamEvent) -> String {
	refusal(
		&format!("I already post in <#{channel}> when **{}** {}.", escape(name), when(event)),
		"To change its message, remove it with `/twitch remove` first.",
	)
}

pub fn not_there(name: &str, channel: Id<ChannelMarker>, event: StreamEvent) -> String {
	refusal(
		&format!("I don't post in <#{channel}> when **{}** {}.", escape(name), when(event)),
		"Use `/twitch show` to see what I post about.",
	)
}

/// When nothing matches, for one streamer or for all.
pub fn none(streamer: Option<&str>) -> String {
	let problem = match streamer {
		Some(name) => format!("This server has no notifications about **{}**.", escape(name)),
		None => "This server has no Twitch notifications.".to_owned(),
	};
	refusal(&problem, "Use `/twitch add` to add one.")
}

pub fn too_many(maximum: usize) -> String {
	refusal(&format!("This server already has {maximum} notifications."), "Remove one with `/twitch remove` first.")
}

pub fn unknown_streamer() -> String {
	refusal("I couldn't find that streamer.", "Use the name in the address of their channel on Twitch.")
}

pub fn unknown_status() -> String {
	refusal("Tell me when to post.", "Choose one from the menu that `status` shows.")
}

pub fn not_allowed_to_mention(channel: Id<ChannelMarker>) -> String {
	refusal(
		&format!("Your message mentions someone that you can't mention in <#{channel}>."),
		"Remove that mention, or ask someone who can.",
	)
}

pub fn unavailable() -> String {
	refusal("I can't post about streams, because I'm not connected to Twitch.", "")
}

pub fn no_answer() -> String {
	refusal("Twitch doesn't answer right now, so nothing changed.", "Try again in a few minutes.")
}

pub fn list(notifications: &[StreamNotification], streamers: &HashMap<String, Streamer>) -> Vec<Component> {
	let mut lines = String::new();
	for (index, notification) in notifications.iter().enumerate() {
		let name = match streamers.get(&notification.streamer) {
			Some(streamer) => format!("**{}**", escape(&streamer.display_name)),
			None => format!("Someone who left Twitch (`{}`)", notification.streamer),
		};
		let mut line = format!("{name} {}: <#{}>\n", when(notification.event), notification.channel_id);
		if let Some(message) = &notification.message {
			let message = message.split_whitespace().collect::<Vec<_>>().join(" ");
			line.push_str(&format!("-# {}\n", shorten(&message, 100)));
		}
		if length(&lines) + length(&line) > MAXIMUM_TEXT - 100 {
			lines
				.push_str(&format!("-# And {} more. Use `streamer` to see those of one.", notifications.len() - index));
			break;
		}
		lines.push_str(&line);
	}
	card(Tone::Blue, vec![text("**Twitch notifications**".to_owned()), text(lines)])
}
