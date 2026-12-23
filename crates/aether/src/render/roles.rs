//! The answers of the commands about roles that Skyra gives.

use aether_db::settings::{Kind, ReactionRole, RoleRefusal};
use aether_store::Guild;
use percent_encoding::percent_decode_str;
use twilight_model::{
	channel::message::Component,
	guild::Permissions,
	id::{
		Id,
		marker::{GuildMarker, RoleMarker, UserMarker},
	},
	user::User,
};

use super::{
	MAXIMUM_TEXT, Tone, card,
	commands::{CROSS, TICK, pages, refusal},
	escape, length,
	settings::{emoji, plain},
	text,
};
use crate::roles::Setup;

/// The reasons in the audit log.
pub const REACTION: &str = "Reaction role";
/// In Discord's audit log.
pub const NEW_NAME: &str = "The name of a new member was hard to type or moved them up";
pub const FIRST_ROLE: &str = "First role of new members";
pub const PUBLIC_ROLE: &str = "Public role, by the member with /roles";
pub const ONE_OF_SET: &str = "Members can only have one role of this set";

pub fn setup_reason(user: &User) -> String {
	format!("Restriction role set up by {} ({})", user.name, user.id)
}

pub fn cannot_react(user: Id<UserMarker>) -> String {
	refusal(
		&format!("<@{user}>, I'm not allowed to give you the role of that reaction."),
		"A moderator can fix this: I need the **Manage Roles** permission, and my highest role has to be above it.",
	)
}

pub(super) fn roles(roles: &[Id<RoleMarker>]) -> String {
	let mut shown = String::new();
	for (index, role) in roles.iter().enumerate() {
		if index > 0 {
			shown.push_str(", ");
		}
		if length(&shown) > 1500 {
			return format!("{shown}and {} more", roles.len() - index);
		}
		shown = format!("{shown}<@&{role}>");
	}
	shown
}

fn bold(name: &str) -> String {
	format!("**{}**", escape(name))
}

pub fn missing_permissions(missing: Permissions) -> String {
	let names =
		[(Permissions::MANAGE_ROLES, "**Manage Roles**"), (Permissions::MANAGE_CHANNELS, "**Manage Channels**")];
	let names = names.iter().filter(|(permission, _)| missing.contains(*permission)).map(|(_, name)| *name);
	let names = names.collect::<Vec<_>>().join(" and ");
	refusal(&format!("You need {names} for that."), "An administrator can give it to one of your roles.")
}

pub fn skyra_needs_manage_roles() -> String {
	refusal(
		"I need the **Manage Roles** permission for that.",
		"Give it to my role in Server Settings > Roles, then try again.",
	)
}

pub fn refused(role: Id<RoleMarker>, reason: RoleRefusal) -> String {
	let (reason, way_out) = match reason {
		RoleRefusal::AboveSkyra => {
			("it isn't below mine", "Move my role higher in Server Settings > Roles, then try again.")
		}
		RoleRefusal::AboveUser => ("it isn't below yours", "Ask someone with a higher role."),
		RoleRefusal::InUse => ("another restriction or the mute has it", "Choose another role."),
		RoleRefusal::ManageRoles => {
			("you need the **Manage Roles** permission for it", "An administrator can give it to one of your roles.")
		}
		RoleRefusal::NotAssignable => ("nobody can give that role", "Choose another role."),
	};
	refusal(&format!("I can't use <@&{role}>, because {reason}."), way_out)
}

pub fn no_roles() -> String {
	refusal("I didn't find a role of this server in `roles`.", "Mention them, like `@Red @Blue`.")
}

pub fn no_public_roles() -> String {
	refusal("This server has no public roles.", "An administrator can add some with `/conf set roles.public`.")
}

pub fn not_public() -> String {
	refusal("That isn't a public role of this server.", "Use `/roles list` to see them.")
}

pub fn public_roles(public: &[Id<RoleMarker>]) -> Vec<Component> {
	let footer = "-# Get or drop one with `/roles toggle`.".to_owned();
	card(Tone::Blue, vec![text("**Public roles**".to_owned()), text(roles(public)), text(footer)])
}

pub fn public_role_given(role: Id<RoleMarker>, taken: &[Id<RoleMarker>]) -> String {
	let answer = format!("{TICK} You now have <@&{role}>.");
	if taken.is_empty() { answer } else { format!("{answer}\n-# You no longer have {}.", roles(taken)) }
}

pub fn public_role_dropped(role: Id<RoleMarker>) -> String {
	format!("{TICK} You no longer have <@&{role}>.")
}

pub fn unknown_set(name: &str) -> String {
	refusal(&format!("There's no set called {}.", bold(name)), "Use `/role-sets list` to see them.")
}

pub fn not_in_set(name: &str) -> String {
	refusal(&format!("None of those roles are in {}.", bold(name)), "Use `/role-sets list` to see them.")
}

pub fn no_sets() -> String {
	refusal("This server has no role sets.", "Use `/role-sets add` to make one.")
}

pub fn set_changed(name: &str, remaining: &[Id<RoleMarker>]) -> String {
	if remaining.is_empty() {
		return format!("{TICK} Deleted {}, as it has no roles left.", bold(name));
	}
	format!("{TICK} Members can now have one of these from {}: {}", bold(name), roles(remaining))
}

pub fn set_deleted(name: &str) -> String {
	format!("{TICK} Deleted {}.", bold(name))
}

pub fn sets_deleted() -> String {
	format!("{TICK} Deleted every role set.")
}

pub fn sets(sets: &[(&str, Vec<Id<RoleMarker>>)]) -> Vec<Component> {
	let mut lines = String::new();
	for (index, (name, members)) in sets.iter().enumerate() {
		let shown = if members.is_empty() { "no roles left".to_owned() } else { roles(members) };
		let line = format!("{}: {shown}\n", bold(name));
		if length(&lines) + length(&line) > MAXIMUM_TEXT - 100 {
			lines.push_str(&format!("-# And {} more.", sets.len() - index));
			break;
		}
		lines.push_str(&line);
	}
	card(Tone::Blue, vec![text("**Role sets**".to_owned()), text(lines)])
}

pub fn sticky(name: &str, sticky: &[Id<RoleMarker>]) -> String {
	format!("{} gets these when they come back: {}", bold(name), roles(sticky))
}

pub fn sticky_added(name: &str, role: Id<RoleMarker>) -> String {
	format!("{TICK} {} will get <@&{role}> again when they come back.", bold(name))
}

pub fn sticky_removed(name: &str, role: Id<RoleMarker>) -> String {
	format!("{TICK} {} will no longer get <@&{role}> when they come back.", bold(name))
}

pub fn sticky_reset(name: &str) -> String {
	format!("{TICK} {} will no longer get any role when they come back.", bold(name))
}

pub fn already_sticky(name: &str, role: Id<RoleMarker>) -> String {
	refusal(&format!("<@&{role}> is already a sticky role of {}.", bold(name)), "")
}

pub fn not_sticky(name: &str, role: Option<Id<RoleMarker>>) -> String {
	match role {
		Some(role) => refusal(&format!("<@&{role}> isn't a sticky role of {}.", bold(name)), ""),
		None => refusal(&format!("{} has no sticky roles.", bold(name)), "Use `/sticky-roles add` to add one."),
	}
}

pub fn unknown_emoji() -> String {
	refusal("That isn't an emoji I can use.", "Choose one from Discord's emoji menu.")
}

pub fn no_target() -> String {
	refusal("Tell me what members react to.", "Fill in `message`, `channel`, or both.")
}

pub fn unknown_message() -> String {
	refusal("I couldn't find that message.", "Use its link, or its ID with the `channel` it is in.")
}

pub fn reaction_exists() -> String {
	refusal("That reaction already gives a role there.", "Use `/reaction-roles show` to see them.")
}

pub fn unknown_reaction() -> String {
	refusal("I don't know that reaction role.", "Choose one from the menu that `reaction-role` shows.")
}

pub fn no_reactions() -> String {
	refusal("This server has no reaction roles.", "Use `/reaction-roles add` to make one.")
}

/// The message of a reaction role, or its channel.
fn place(guild: Id<GuildMarker>, entry: &ReactionRole) -> String {
	match entry.message {
		Some(message) => format!("https://discord.com/channels/{guild}/{}/{message}", entry.channel),
		None => format!("any message in <#{}>", entry.channel),
	}
}

pub fn reaction_added(guild: Id<GuildMarker>, entry: &ReactionRole) -> String {
	format!(
		"{TICK} Members now get <@&{}> when they react with {} to {}",
		entry.role,
		emoji(&entry.emoji),
		place(guild, entry)
	)
}

pub fn reaction_removed(guild: Id<GuildMarker>, entry: &ReactionRole) -> String {
	format!(
		"{TICK} Members no longer get <@&{}> when they react with {} to {}",
		entry.role,
		emoji(&entry.emoji),
		place(guild, entry)
	)
}

pub fn reactions_removed() -> String {
	format!("{TICK} Removed every reaction role. Members keep the roles they have.")
}

/// What stands for a reaction role in the menu. It has to be short, and an
/// encoded emoji may not be.
pub fn reaction_id(entry: &ReactionRole) -> String {
	let target = entry.message.map_or(entry.channel.get(), Id::get);
	format!("{target}.{}.{}", entry.role, percent_decode_str(&entry.emoji).decode_utf8_lossy())
}

pub fn reaction_choice(guild: &Guild, entry: &ReactionRole) -> String {
	let emoji = plain(guild, Kind::Emoji, &entry.emoji);
	let role = plain(guild, Kind::Role, &entry.role.to_string());
	let channel = plain(guild, Kind::TextChannel, &entry.channel.to_string());
	let message = entry.message.map_or("any message".to_owned(), |message| format!("message {message}"));
	format!("{emoji} {role} · {channel} · {message}")
}

pub fn reactions(
	guild: Id<GuildMarker>,
	entries: &[ReactionRole],
	owner: Id<UserMarker>,
	page: usize,
	count: usize,
) -> Vec<Component> {
	let lines =
		entries.iter().map(|entry| format!("{} <@&{}> · {}", emoji(&entry.emoji), entry.role, place(guild, entry)));
	let mut components = vec![text("**Reaction roles**".to_owned()), text(lines.collect::<Vec<_>>().join("\n"))];
	components.extend(pages(page as i64, count as i64, |page| format!("reaction-roles:{owner}:{page}")));
	card(Tone::Blue, components)
}

pub fn shared_role() -> String {
	refusal(
		"I can't replace the current role, because the mute or another restriction uses it too and some members have it.",
		"Lift their restrictions first.",
	)
}

pub fn too_many_roles() -> String {
	refusal("This server can't have more roles.", "Delete one, or choose a `role` to use.")
}

pub fn set_up(setup: &Setup) -> String {
	let mut answer = format!("{TICK} The restriction now uses <@&{}>.", setup.role);
	if setup.failed_channels > 0 {
		let channels = if setup.failed_channels == 1 { "channel" } else { "channels" };
		answer = format!(
			"{answer}\n{CROSS} I couldn't change {} {channels}, so it doesn't apply there.\n-# Let me view and manage the permissions of every channel, then try again.",
			setup.failed_channels
		);
	}
	if !setup.failed_members.is_empty() {
		let members = setup.failed_members.iter().take(20).map(|user| format!("<@{user}>")).collect::<Vec<_>>();
		answer = format!(
			"{answer}\n{CROSS} I couldn't take the previous role from {} of the restricted members: {}\n-# Use the command again to try again, or take it from them.",
			setup.failed_members.len(),
			members.join(" ")
		);
	}
	answer
}
