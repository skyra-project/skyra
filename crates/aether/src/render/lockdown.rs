//! The answers of `/lockdown`.

use time::OffsetDateTime;
use twilight_model::{
	channel::message::{Component, component::ButtonStyle},
	id::{
		Id,
		marker::{ChannelMarker, RoleMarker},
	},
};

use super::{
	at,
	commands::{CROSS, TICK, button, lacks, not_ready, refusal, row},
	permissions::names,
	text,
};
use crate::lockdown::{Done, Failures, LockdownError, Place};

/// The reason in the audit log when the time is over.
pub const ENDED: &str = "The lockdown has ended";

/// The most channels to name in an answer.
const MOST_CHANNELS: usize = 20;

/// The channel, or the server.
fn what(place: Place) -> String {
	place.channel.map_or_else(|| "the server".to_owned(), |channel| format!("<#{channel}>"))
}

fn role(place: Place) -> String {
	if place.role == place.guild.cast::<RoleMarker>() { "@everyone".to_owned() } else { format!("<@&{}>", place.role) }
}

fn until(time: OffsetDateTime) -> String {
	format!(" until {}", at(time, 'f'))
}

pub fn locked(place: Place, done: Done) -> String {
	let role = role(place);
	let mut lines =
		vec![format!("{TICK} Locked {} for {role}{}.", what(place), done.ends_at.map(until).unwrap_or_default())];
	if place.channel.is_none() {
		lines.push(format!("-# Voice channels stay open, and so do channels that let {role} talk by themselves."));
	}
	if done.is_category {
		lines.push("-# Channels that aren't synced with the category keep their own permissions.".to_owned());
	}
	if !done.kept.is_empty() {
		lines.push(format!("-# I don't have these permissions, so I couldn't deny them: **{}**.", names(done.kept)));
	}
	lines.join("\n")
}

pub fn unlocked(place: Place, failures: &Failures) -> String {
	let list = |channels: &[Id<ChannelMarker>]| {
		let more = if channels.len() > MOST_CHANNELS { ", …" } else { "" };
		let channels = channels.iter().take(MOST_CHANNELS).map(|channel| format!("<#{channel}>"));
		channels.collect::<Vec<_>>().join(", ") + more
	};
	let mut text = format!("{TICK} Unlocked {} for {}.", what(place), role(place));
	if !failures.locked.is_empty() {
		text += &format!(
			"\n{CROSS} Discord didn't let me unlock these channels, so they're still locked: {}\n-# Check my permissions there, then unlock each of them.",
			list(&failures.locked)
		);
	}
	if !failures.opened.is_empty() {
		text += &format!(
			"\n{CROSS} These channels had their own lockdown, but Discord didn't let me lock them again, so they're open: {}\n-# Check my permissions there, then lock each of them.",
			list(&failures.opened)
		);
	}
	text
}

pub fn role_not_below_yours() -> String {
	refusal(
		"I can't change that role in the whole server, because it isn't below yours.",
		"Ask someone with a higher role.",
	)
}

/// `can_manage` is whether whoever asks has the permissions of the command, to
/// look at them again after the answer.
pub fn confirm(place: Place, can_manage: bool) -> Vec<Component> {
	let (what, role) = (what(place), role(place));
	let channel = place.channel.map_or(0, Id::get);
	let id = format!("lockdown:unlock:{channel}:{}:{}", place.role, u8::from(can_manage));
	vec![
		text(format!(
			"I haven't locked {what} for {role}, so it may be read-only on purpose. Do you want to let them send messages?"
		)),
		row(vec![
			button("Unlock", Some(id), ButtonStyle::Danger),
			button("Cancel", Some(format!("lockdown:cancel:{channel}")), ButtonStyle::Secondary),
		]),
	]
}

pub fn left_alone(channel: u64) -> String {
	format!("I left <#{channel}> as it was.")
}

/// Why it did not work. `None` when it is nobody's fault but Skyra's.
pub fn failed(place: Place, error: &LockdownError) -> Option<String> {
	const MOVE_ROLE: &str = "Move my role higher in Server Settings > Roles, then try again.";
	let (what, role) = (what(place), role(place));
	let (problem, way_out) = match error {
		LockdownError::AlreadyLocked => (format!("{what} is already locked for {role}."), ""),
		LockdownError::NotLocked if place.channel.is_none() => {
			(format!("I haven't locked the server for {role}."), "Channels are unlocked one by one.")
		}
		LockdownError::NotLocked => (format!("{what} isn't locked for {role}."), ""),
		LockdownError::EveryoneCan => (
			format!("That would change nothing for {role}, because everyone in the server can send messages."),
			"Leave out the role to lock the server for everyone.",
		),
		LockdownError::Administrator => {
			(format!("I can't lock out {role}, because it has the **Administrator** permission."), "")
		}
		LockdownError::Lacks(missing) => return Some(lacks(*missing, place.channel?)),
		LockdownError::RoleUnmanageable => {
			(format!("I can't change {role}. I need the **Manage Roles** permission, and a role above it."), MOVE_ROLE)
		}
		LockdownError::LacksOwn(missing) => (
			format!("I need these permissions first, or I couldn't unlock it later: **{}**.", names(*missing)),
			"Give them to my role in Server Settings > Roles, then try again.",
		),
		LockdownError::Changed => {
			(format!("Someone locked {what} for {role} in the meantime, so I left it as it is."), "Try again.")
		}
		LockdownError::Gone => ("That channel or role no longer exists.".to_owned(), ""),
		LockdownError::Forbidden => (
			"Discord doesn't let me do that.".to_owned(),
			"Check that I can manage the channel and its permissions, then try again.",
		),
		LockdownError::NotReady => return Some(not_ready()),
		LockdownError::Unclear(_) => {
			(format!("Discord didn't tell me whether {what} is locked now."), "Have a look, and use the command again.")
		}
		LockdownError::Unknown
		| LockdownError::Database(_)
		| LockdownError::Unreadable(_)
		| LockdownError::Discord(_) => return None,
	};
	let mut problem = problem;
	if problem.starts_with("the server") {
		problem.replace_range(..1, "T");
	}
	Some(refusal(&problem, way_out))
}
