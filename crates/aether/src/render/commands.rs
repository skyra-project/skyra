//! The answers to commands.

use aether_db::{Case, CaseError, CaseFilter, CaseFlags, CaseKind};
use time::Duration;
use twilight_model::{
	channel::message::{
		Component,
		component::{
			ActionRow, Button, ButtonStyle, SelectMenu, SelectMenuOption, SelectMenuType, Separator,
			SeparatorSpacingSize,
		},
	},
	guild::Permissions,
	id::{
		Id,
		marker::{ChannelMarker, RoleMarker, UserMarker},
	},
};

use super::{
	Tone, at, card, duration, escape,
	moderation::{ending, title},
	moderator,
	permissions::names,
	person, quoted, shorten, text,
};
use crate::moderation::ModerationError;

pub(super) const TICK: &str = "<:greenTick:637706251253317669>";
pub(super) const CROSS: &str = "<:redCross:637706251257511973>";

/// What someone is told who tries something that they or Skyra cannot do.
pub(super) fn refusal(problem: &str, way_out: &str) -> String {
	let text = format!("{CROSS} {problem}");
	if way_out.is_empty() { text } else { format!("{text}\n-# {way_out}") }
}

pub fn unexpected() -> String {
	refusal("Something went wrong on my side, so I couldn't do that.", "Try again in a minute.")
}

pub fn expired() -> String {
	refusal("These buttons no longer work.", "Use the command again to get new ones.")
}

pub fn not_yours() -> String {
	refusal("Only the person who used the command can use these.", "Use the command yourself to get your own.")
}

pub fn not_ready() -> String {
	refusal("I've just started and don't know this server yet.", "Try again in a minute.")
}

/// What Skyra needs in a channel.
pub fn lacks(missing: Permissions, channel: Id<ChannelMarker>) -> String {
	refusal(
		&format!("I need these permissions in <#{channel}>: **{}**.", names(missing)),
		"Give them to my role in the channel's settings, then try again.",
	)
}

/// What a member needs in a channel other than the one they are in.
pub fn member_lacks(missing: Permissions, channel: Id<ChannelMarker>) -> String {
	refusal(&format!("You need these permissions in <#{channel}>: **{}**.", names(missing)), "")
}

pub fn unknown_duration(text: &str) -> String {
	refusal(
		&format!("I don't understand **{}** as a duration.", escape(&shorten(text, 50))),
		"Write it like `30m`, `1d12h` or `2 weeks`.",
	)
}

pub fn duration_out_of_range(minimum: Duration, maximum: Duration) -> String {
	let range = if minimum.is_positive() {
		format!("between {} and {}", duration(minimum), duration(maximum))
	} else {
		format!("at most {}", duration(maximum))
	};
	refusal(&format!("That duration has to be {range}."), "")
}

pub fn moderation_dm(enabled: bool) -> String {
	if enabled {
		format!("{TICK} I'll message you when you're moderated in a server.")
	} else {
		format!("{TICK} I'll no longer message you when you're moderated.")
	}
}

pub fn use_timeout() -> String {
	"`/mute` no longer mutes anyone. Please use `/timeout` instead.".to_owned()
}

/// An action by a command, for the texts about it.
#[derive(Clone, Copy, Debug)]
pub struct Deed<'a> {
	pub kind: CaseKind,
	pub lift: bool,
	pub user: &'a str,
	pub role: Option<Id<RoleMarker>>,
}

impl Deed<'_> {
	/// After "I can't".
	fn plan(self) -> String {
		self.words().0
	}

	/// As the start of a sentence.
	fn result(self) -> String {
		self.words().1
	}

	fn words(self) -> (String, String) {
		let user = format!("**{}**", escape(self.user));
		let role = self.role.map_or("a role".to_owned(), |role| format!("<@&{role}>"));
		let both = |plan: &str, result: &str| (format!("{plan} {user}"), format!("{result} {user}"));
		let restriction = |doing: &str, to_do: &str| {
			if self.lift {
				(format!("let {user} {to_do} again"), format!("Let {user} {to_do} again"))
			} else {
				(format!("stop {user} from {doing}"), format!("Stopped {user} from {doing}"))
			}
		};
		match (self.kind, self.lift) {
			(CaseKind::Ban, false) => both("ban", "Banned"),
			(CaseKind::Ban, true) => both("unban", "Unbanned"),
			(CaseKind::Softban, _) => both("softban", "Softbanned"),
			(CaseKind::Kick, _) => both("kick", "Kicked"),
			(CaseKind::Timeout, false) => both("time out", "Timed out"),
			(CaseKind::Timeout, true) => both("lift the timeout of", "Lifted the timeout of"),
			(CaseKind::Warning, false) => both("warn", "Warned"),
			(CaseKind::Warning, true) => both("lift a warning of", "Lifted a warning of"),
			(CaseKind::Note, _) => both("add a note to", "Added a note to"),
			(CaseKind::Mute, false) => both("mute", "Muted"),
			(CaseKind::Mute, true) => both("unmute", "Unmuted"),
			(CaseKind::VoiceKick, _) => {
				(format!("disconnect {user} from voice"), format!("Disconnected {user} from voice"))
			}
			(CaseKind::VoiceMute, false) => {
				(format!("mute {user} in voice channels"), format!("Muted {user} in voice channels"))
			}
			(CaseKind::VoiceMute, true) => {
				(format!("unmute {user} in voice channels"), format!("Unmuted {user} in voice channels"))
			}
			(CaseKind::SetNickname, _) => both("change the nickname of", "Changed the nickname of"),
			(CaseKind::RoleAdd, false) | (CaseKind::RoleRemove, true) => {
				(format!("give {role} to {user}"), format!("Gave {role} to {user}"))
			}
			(CaseKind::RoleRemove, false) | (CaseKind::RoleAdd, true) => {
				(format!("take {role} from {user}"), format!("Took {role} from {user}"))
			}
			(CaseKind::RestrictedAttachment, _) => restriction("sending attachments", "send attachments"),
			(CaseKind::RestrictedEmbed, _) => restriction("sending embeds", "send embeds"),
			(CaseKind::RestrictedEmoji, _) => restriction("using external emojis", "use external emojis"),
			(CaseKind::RestrictedReaction, _) => restriction("adding reactions", "add reactions"),
			(CaseKind::RestrictedVoice, _) => restriction("joining voice channels", "join voice channels"),
		}
	}
}

/// Why nobody even tried.
#[derive(Clone, Copy, Debug)]
pub enum Refusal {
	Yourself,
	Skyra,
	Owner,
	AboveSkyra,
	AboveYou,
	EveryoneRole,
	RoleAboveYou,
	/// They only have the permission in the channel they are in.
	OnlyHere(Permissions),
	MoveMembers,
}

pub fn refused(deed: Deed<'_>, reason: Refusal) -> String {
	const ASK: &str = "An administrator can give it to one of your roles.";
	const MOVE_ROLE: &str = "Move my role higher in Server Settings > Roles, then try again.";
	let (reason, way_out) = match reason {
		Refusal::Yourself => ("because that's you", "Ask another moderator."),
		Refusal::Skyra => ("because that's me", ""),
		Refusal::Owner => ("because they own the server", ""),
		Refusal::AboveSkyra => ("because their highest role isn't below mine", MOVE_ROLE),
		Refusal::AboveYou => ("because their highest role isn't below yours", "Ask someone with a higher role."),
		Refusal::EveryoneRole => ("because everyone has that role", "Choose another role."),
		Refusal::RoleAboveYou => ("because that role isn't below yours", "Ask someone with a higher role."),
		Refusal::OnlyHere(Permissions::MUTE_MEMBERS) => {
			("because you only have the **Mute Members** permission in this channel, not in the whole server", ASK)
		}
		Refusal::OnlyHere(_) => {
			("because you only have the **Manage Roles** permission in this channel, not in the whole server", ASK)
		}
		Refusal::MoveMembers => ("because you need the **Move Members** permission in the whole server for it", ASK),
	};
	refusal(&format!("I can't {}, {reason}.", deed.plan()), way_out)
}

/// Why it did not work. `None` when it is nobody's fault but Skyra's.
pub fn failed(deed: Deed<'_>, error: &ModerationError) -> Option<String> {
	let missing;
	let (reason, way_out) = match error {
		ModerationError::AlreadyActive if deed.kind == CaseKind::Softban => {
			("because they're already banned", "Use `/case list` to see their cases.")
		}
		ModerationError::AlreadyActive => ("because that's already done", "Use `/case list` to see their cases."),
		ModerationError::NotActive => ("because there's nothing to lift", "Use `/case list` to see their cases."),
		ModerationError::NotMember => ("because they aren't in this server", ""),
		ModerationError::NotInVoice => ("because they aren't in a voice channel", "Try again once they join one."),
		ModerationError::MissingPermission(permission) => {
			missing = format!("because I need the **{}** permission", permission_name(*permission));
			(&*missing, "Give it to my role in Server Settings > Roles, then try again.")
		}
		ModerationError::Forbidden => (
			"because Discord doesn't let me",
			"Check that my role is above theirs, and that they aren't an administrator.",
		),
		ModerationError::RoleNotConfigured if deed.role.is_some() => {
			("because that role no longer exists", "Choose another role.")
		}
		ModerationError::RoleNotConfigured => (
			"because this server hasn't chosen a role for it",
			"An administrator can choose one with `/setup restriction-role`.",
		),
		ModerationError::RoleManaged => {
			("because only the integration that owns that role can give or take it", "Choose another role.")
		}
		ModerationError::RoleAbove => {
			("because the role isn't below mine", "Move my role higher in Server Settings > Roles, then try again.")
		}
		ModerationError::NoDuration => ("because it needs a duration", "Write it like `30m` or `1d12h`."),
		ModerationError::NotRecorded(_) => {
			return Some(refusal(
				&format!("{}, but I couldn't save a case about it yet.", deed.result()),
				"I'll keep trying.",
			));
		}
		ModerationError::Unclear(_) => {
			return Some(refusal(
				&format!("Discord didn't tell me whether I could {}.", deed.plan()),
				"I'll check again soon, and save a case if it worked.",
			));
		}
		ModerationError::NotDue
		| ModerationError::Database(_)
		| ModerationError::Unreadable(_)
		| ModerationError::Discord(_) => return None,
	};
	Some(refusal(&format!("I can't {}, {reason}.", deed.plan()), way_out))
}

fn permission_name(permission: Permissions) -> &'static str {
	match permission {
		Permissions::BAN_MEMBERS => "Ban Members",
		Permissions::KICK_MEMBERS => "Kick Members",
		Permissions::MODERATE_MEMBERS => "Timeout Members",
		Permissions::MUTE_MEMBERS => "Mute Members",
		Permissions::MOVE_MEMBERS => "Move Members",
		Permissions::MANAGE_NICKNAMES => "Manage Nicknames",
		_ => "Manage Roles",
	}
}

/// What to say below a confirmation.
#[derive(Clone, Copy, Debug, Default)]
pub struct Notes {
	pub is_notice_lost: bool,
	pub is_image_lost: bool,
	pub has_log: bool,
}

pub fn done(deed: Deed<'_>, case: &Case, shows_reason: bool, notes: Notes) -> String {
	let mut text = format!("{TICK} {}", deed.result());
	let is_unban_owed = deed.kind == CaseKind::Softban && case.kind == Some(CaseKind::Ban);
	if let Some(length) = case.duration.filter(|_| !is_unban_owed) {
		text = format!("{text} for {}", duration(length));
	}
	text = format!("{text}. This is case {}.", case.id);
	if let Some(reason) = case.reason.as_deref().filter(|_| shows_reason) {
		text = format!("{text}\n{}", quoted(reason));
	}
	if notes.is_notice_lost {
		text.push_str("\n-# I couldn't message them about it.");
	}
	if notes.is_image_lost {
		text.push_str(if notes.has_log {
			"\n-# I couldn't keep the image."
		} else {
			"\n-# I didn't keep the image, because this server has no moderation log."
		});
	}
	if is_unban_owed {
		text.push_str("\n-# I couldn't unban them yet. I'll keep trying.");
	}
	text
}

pub fn bad_evidence() -> String {
	refusal("The evidence has to be a PNG, JPEG, GIF or WebP image of at most 10 MB.", "")
}

pub fn note_added(user: &str, id: i32) -> String {
	format!("{TICK} Added a note to **{}** as case {id}.\n-# Only moderators can see it.", escape(user))
}

pub fn note_removed(id: i64) -> String {
	format!("{TICK} Removed note {id}.")
}

pub fn no_such_note(id: i64) -> String {
	refusal(&format!("You have no note with number {id}."), "Someone with `/case` can delete the notes of others.")
}

pub fn not_your_note() -> String {
	refusal(
		"Only the moderator who wrote a note can change it.",
		"You can delete it, or add your own with `/note add`.",
	)
}

pub fn notes_are_for_moderators() -> String {
	refusal(
		"You need the **Moderate Members** permission for notes.",
		"An administrator can give it to one of your roles.",
	)
}

pub fn empty_note() -> String {
	refusal("A note needs some text.", "")
}

pub fn case_edited(id: i32) -> String {
	format!("{TICK} Changed case {id}.")
}

/// `was_pending` is whether Skyra was going to end the action.
pub fn case_closed(id: i32, deleted: bool, was_pending: bool) -> String {
	let done = if deleted { "Deleted" } else { "Archived" };
	let note = if was_pending { "\n-# What it did still applies, and I'll no longer end it." } else { "" };
	format!("{TICK} {done} case {id}.{note}")
}

pub fn nothing_to_edit() -> String {
	refusal("There's nothing to change.", "Fill in the reason, the duration, or both.")
}

/// `None` when it is nobody's fault but Skyra's.
pub fn case_failed(id: i64, error: &CaseError) -> Option<String> {
	Some(match error {
		CaseError::NotFound => {
			refusal(&format!("This server has no case {id}."), "Use `/case list` to find its number.")
		}
		CaseError::DurationNotEditable => refusal(
			&format!("The duration of case {id} can't be changed."),
			"For a timeout, use `/untimeout` and then `/timeout` again. Kicks and lifted actions have no duration.",
		),
		CaseError::Closed => refusal(&format!("Case {id} is already over, so its duration can't be changed."), ""),
		CaseError::InPast => {
			refusal("With that duration, it would already be over.", "The duration counts from when the case was made.")
		}
		CaseError::Database(_) => return None,
	})
}

/// A page of cases.
#[derive(Clone, Debug)]
pub struct CaseList<'a> {
	/// The name of the user in the filter.
	pub user: Option<&'a str>,
	pub filter: CaseFilter,
	/// How many cases there are of each kind, on all pages.
	pub counts: &'a [(Option<CaseKind>, i64)],
	/// Empty for only the counts.
	pub cases: &'a [Case],
	/// From zero.
	pub page: i64,
	pub pages: i64,
	/// Who can use the buttons.
	pub owner: Id<UserMarker>,
}

pub fn case_list(list: &CaseList<'_>) -> Vec<Component> {
	let separator = || {
		Component::Separator(Separator { divider: Some(true), id: None, spacing: Some(SeparatorSpacingSize::Small) })
	};
	let total = list.counts.iter().map(|(_, count)| count).sum::<i64>();
	let mut heading = format!(
		"### {total} {}{}",
		if list.filter.is_pending { "active " } else { "" },
		if total == 1 { "case" } else { "cases" }
	);
	if let (Some(name), Some(id)) = (list.user, list.filter.user) {
		heading = format!("{heading} for {}", person(name, id));
	}
	let counts = list.counts.iter().map(|(kind, count)| match kind {
		Some(kind) => format!("{} × {count}", title(*kind, false, false)),
		None => format!("Lifted or archived × {count}"),
	});
	let counts = counts.collect::<Vec<_>>().join(", ");
	let mut components = vec![text(if counts.is_empty() { heading } else { format!("{heading}\n{counts}") })];

	if !list.cases.is_empty() {
		components.push(separator());
		components.extend(list.cases.iter().map(|case| text(case_line(case, list.filter.user.is_none()))));
		components.push(separator());
		components.push(row(vec![Component::SelectMenu(SelectMenu {
			channel_types: None,
			custom_id: format!("case:open:{}", list.owner),
			default_values: None,
			disabled: false,
			id: None,
			kind: SelectMenuType::Text,
			max_values: None,
			min_values: None,
			options: Some(list.cases.iter().map(case_option).collect()),
			placeholder: Some("Open a case".to_owned()),
			required: None,
		})]));
	}
	if !list.cases.is_empty() {
		components.extend(pages(list.page, list.pages, |page| page_id(list, page)));
	}
	card(Tone::Blue, components)
}

/// What a button asks for, which `/case` reads again.
fn page_id(list: &CaseList<'_>, page: i64) -> String {
	let user = list.filter.user.map_or(0, Id::get);
	let kind = list.filter.kind.map_or(-1, |kind| kind as i16);
	let [is_pending, without_notes] = [list.filter.is_pending, list.filter.without_notes].map(u8::from);
	format!("case:list:{}:{page}:{user}:{kind}:{is_pending}:{without_notes}", list.owner)
}

fn case_line(case: &Case, shows_user: bool) -> String {
	let mut line = format!("**{}** · **{}**", case.id, case_title(case));
	if let Some(created_at) = case.created_at {
		line = format!("{line} · {}", at(created_at, 'R'));
	}
	if case.flags.contains(CaseFlags::ARCHIVED) {
		line.push_str(" · archived");
	} else if let Some(end) = ending(case) {
		line = format!("{line} · {end}");
	}
	if let Some(reason) = one_line(case.reason.as_deref()) {
		line = format!("{line}\n> {}", shorten(&reason, 150));
	}
	let by = format!("by {}", super::moderation::author(case));
	match case.user_id.filter(|_| shows_user) {
		Some(user) => format!("{line}\n-# {} · {by}", moderator(user)),
		None => format!("{line}\n-# {by}"),
	}
}

fn case_option(case: &Case) -> SelectMenuOption {
	SelectMenuOption {
		default: false,
		description: one_line(case.reason.as_deref()).map(|reason| shorten(&reason, 100)),
		emoji: None,
		label: format!("{} · {}", case.id, case_title(case)),
		value: case.id.to_string(),
	}
}

fn case_title(case: &Case) -> &'static str {
	case.kind
		.map_or("Unknown action", |kind| title(kind, case.flags.contains(CaseFlags::UNDO), case.duration.is_some()))
}

fn one_line(text: Option<&str>) -> Option<String> {
	let line = text?.split_whitespace().collect::<Vec<_>>().join(" ");
	(!line.is_empty()).then_some(line)
}

pub(super) fn row(components: Vec<Component>) -> Component {
	Component::ActionRow(ActionRow { components, id: None })
}

/// The buttons to turn the page, counted from zero, if there are more.
pub(super) fn pages(page: i64, count: i64, id: impl Fn(i64) -> String) -> Option<Component> {
	(count > 1).then(|| {
		row(vec![
			button("Previous", (page > 0).then(|| id(page - 1)), ButtonStyle::Secondary),
			button(&format!("{} of {count}", page + 1), None, ButtonStyle::Secondary),
			button("Next", (page + 1 < count).then(|| id(page + 1)), ButtonStyle::Secondary),
		])
	})
}

/// Without an ID, it cannot be pressed.
pub(super) fn button(label: &str, id: Option<String>, style: ButtonStyle) -> Component {
	Component::Button(Button {
		disabled: id.is_none(),
		// Every button of a message needs its own.
		custom_id: Some(id.unwrap_or_else(|| format!("none:{label}"))),
		emoji: None,
		id: None,
		label: Some(label.to_owned()),
		sku_id: None,
		style,
		url: None,
	})
}
