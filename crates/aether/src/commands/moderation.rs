//! The commands that act on a user. They take the same options, so each is only
//! a line in a table.

use aether_db::CaseKind;
use anyhow::Context;
use time::Duration;
use twilight_model::{
	application::command::{Command, CommandOption},
	channel::Attachment,
	guild::Permissions,
};
use twilight_util::builder::command::{
	AttachmentBuilder, BooleanBuilder, RoleBuilder, StringBuilder, SubCommandBuilder, UserBuilder,
};

use super::{Answer, Failure, Invocation, Options, Result, guild_command};
use crate::{
	moderation::{Action, DirectMessage, Evidence, Request, Restriction},
	render::commands::{self as render, Deed, Notes, Refusal},
};

const MAXIMUM_DURATION: Duration = Duration::days(365);
const MINIMUM_DURATION: Duration = Duration::seconds(5);
/// How far back Discord deletes messages with a ban.
const MAXIMUM_DELETION: Duration = Duration::days(7);
/// The largest file that Discord lets bots upload in every guild.
const MAXIMUM_EVIDENCE: u64 = 10 * 1024 * 1024;

const COMMANDS: [(&str, &str, Permissions); 14] = [
	("ban", "Ban a user from the server.", Permissions::BAN_MEMBERS),
	("unban", "Unban a user from the server.", Permissions::BAN_MEMBERS),
	("softban", "Ban and immediately unban a user, deleting their recent messages.", Permissions::BAN_MEMBERS),
	("kick", "Kick a member from the server.", Permissions::KICK_MEMBERS),
	("timeout", "Time out a member.", Permissions::MODERATE_MEMBERS),
	("untimeout", "Remove a member's timeout.", Permissions::MODERATE_MEMBERS),
	("warn", "Warn a member.", Permissions::MODERATE_MEMBERS),
	("mute", "Kept for compatibility, use the timeout command instead.", Permissions::MODERATE_MEMBERS),
	("unmute", "Remove a mute from a member.", Permissions::MODERATE_MEMBERS),
	("nickname", "Set or clear a member's nickname.", Permissions::MANAGE_NICKNAMES),
	("voice", "Moderate members in voice channels.", Permissions::MUTE_MEMBERS),
	("role", "Manage a member's roles.", Permissions::MANAGE_ROLES),
	("restrict", "Restrict what a member can do.", Permissions::MODERATE_MEMBERS),
	("unrestrict", "Lift a restriction from a member.", Permissions::MODERATE_MEMBERS),
];

const SUBCOMMANDS: [(&str, &str, &str); 15] = [
	("voice", "mute", "Mute a member in voice channels."),
	("voice", "unmute", "Unmute a member in voice channels."),
	("voice", "kick", "Disconnect a member from their voice channel."),
	("role", "add", "Add a role to a member."),
	("role", "remove", "Remove a role from a member."),
	("restrict", "attachment", "Stop a member from sending attachments."),
	("restrict", "embed", "Stop a member from sending embeds."),
	("restrict", "emoji", "Stop a member from using external emojis."),
	("restrict", "reaction", "Stop a member from adding reactions."),
	("restrict", "voice", "Stop a member from joining voice channels."),
	("unrestrict", "attachment", "Let a member go back to sending attachments."),
	("unrestrict", "embed", "Let a member go back to sending embeds."),
	("unrestrict", "emoji", "Let a member go back to using external emojis."),
	("unrestrict", "reaction", "Let a member go back to adding reactions."),
	("unrestrict", "voice", "Let a member go back to joining voice channels."),
];

pub fn definitions() -> Vec<Command> {
	let build = |&(name, description, permissions): &(&str, &str, Permissions)| {
		let mut command = guild_command(name, description, permissions);
		let mut is_group = false;
		for (_, subcommand, description) in SUBCOMMANDS.iter().filter(|(group, ..)| *group == name) {
			is_group = true;
			let builder = SubCommandBuilder::new(*subcommand, *description);
			command =
				command.option(options(name, Some(subcommand)).into_iter().fold(builder, SubCommandBuilder::option));
		}
		if !is_group {
			command = options(name, None).into_iter().fold(command, |command, option| command.option(option));
		}
		command.build()
	};
	COMMANDS.iter().map(build).collect()
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Length {
	None,
	Optional,
	Required,
}

fn length(command: &str, subcommand: Option<&str>) -> Length {
	match (command, subcommand) {
		("timeout", _) => Length::Required,
		("ban" | "nickname" | "role" | "restrict", _) | ("voice", Some("mute")) => Length::Optional,
		_ => Length::None,
	}
}

fn options(command: &str, subcommand: Option<&str>) -> Vec<CommandOption> {
	let mut options = vec![UserBuilder::new("user", "The user to run the action on.").required(true).build()];
	match command {
		"ban" | "softban" => options.push(
			StringBuilder::new(
				"delete-messages",
				"Delete messages sent in this period, for example 1d. At most 7 days.",
			)
			.max_length(50)
			.build(),
		),
		"role" => options.push(RoleBuilder::new("role", "The role to add or remove.").required(true).build()),
		"nickname" => options
			.push(StringBuilder::new("nickname", "The new nickname. Leave empty to clear it.").max_length(32).build()),
		_ => {}
	}
	let length = length(command, subcommand);
	if length != Length::None {
		options.push(
			StringBuilder::new("duration", "How long the action lasts, for example 1d12h.")
				.max_length(50)
				.required(length == Length::Required)
				.build(),
		);
	}
	options.extend([
		StringBuilder::new("reason", "The reason for the action.").max_length(500).build(),
		BooleanBuilder::new("dm", "Whether to notify the user by direct message. Defaults to the server's setting.")
			.build(),
		BooleanBuilder::new(
			"anonymous",
			"Whether to hide your name in the direct message. Defaults to the server's setting.",
		)
		.build(),
		AttachmentBuilder::new("evidence", "An image to attach to the case, kept in the moderation log channel.")
			.build(),
	]);
	options
}

/// What a command does, and whether it lifts it.
fn action(command: &str, options: &Options) -> Result<(Action, bool)> {
	let restriction = || {
		Ok::<_, Failure>(Action::Restriction(match options.subcommand.as_deref() {
			Some("attachment") => Restriction::Attachment,
			Some("embed") => Restriction::Embed,
			Some("emoji") => Restriction::Emoji,
			Some("reaction") => Restriction::Reaction,
			Some("voice") => Restriction::Voice,
			_ => return Err(unknown(command)),
		}))
	};
	let deletion = |default| {
		let duration = options.duration("delete-messages", Duration::ZERO, MAXIMUM_DELETION)?;
		Ok::<_, Failure>(duration.unwrap_or(default))
	};
	let role = || options.role("role").context("a required option is missing");
	Ok(match (command, options.subcommand.as_deref()) {
		("ban", _) => (Action::Ban { delete_messages: deletion(Duration::ZERO)? }, false),
		("unban", _) => (Action::Ban { delete_messages: Duration::ZERO }, true),
		("softban", _) => (Action::Softban { delete_messages: deletion(Duration::DAY)? }, false),
		("kick", _) => (Action::Kick, false),
		("timeout", _) => (Action::Timeout, false),
		("untimeout", _) => (Action::Timeout, true),
		("warn", _) => (Action::Warning, false),
		("unmute", _) => (Action::Mute, true),
		("nickname", _) => {
			let nickname = options.string("nickname").map(str::trim).filter(|name| !name.is_empty());
			(Action::Nickname(nickname.map(ToOwned::to_owned)), false)
		}
		("voice", Some("mute")) => (Action::VoiceMute, false),
		("voice", Some("unmute")) => (Action::VoiceMute, true),
		("voice", Some("kick")) => (Action::VoiceKick, false),
		("role", Some("add")) => (Action::RoleAdd(role()?), false),
		("role", Some("remove")) => (Action::RoleRemove(role()?), false),
		("restrict", _) => (restriction()?, false),
		("unrestrict", _) => (restriction()?, true),
		_ => return Err(unknown(command)),
	})
}

fn unknown(command: &str) -> Failure {
	Failure::Unexpected(anyhow::anyhow!("/{command} is not registered by this version"))
}

pub async fn run(invocation: &mut Invocation, command: &str, options: &Options) -> Result {
	if command == "mute" {
		return invocation.answer(Answer::text(render::use_timeout())).await;
	}
	let guild = invocation.guild()?;
	let user = options.user("user").context("a required option is missing")?;
	let (action, lift) = action(command, options)?;
	let deed = Deed { kind: action.kind(), lift, user: &user.name, role: options.role("role") };
	if let Some(refusal) = invocation.refusal(&action, options)? {
		return Err(Failure::Told(render::refused(deed, refusal)));
	}
	let duration = options.duration("duration", MINIMUM_DURATION, MAXIMUM_DURATION)?;
	let evidence = options.attachment("evidence").map(evidence).transpose()?;

	let settings = invocation.bot.settings.get(guild).await?;
	let public = settings.messages_moderation_message_display;
	invocation.defer(public).await?;

	let message = if !options.boolean("dm").unwrap_or(settings.messages_moderation_dm) {
		DirectMessage::None
	} else if options.boolean("anonymous").unwrap_or(!settings.messages_moderator_name_display) {
		DirectMessage::Anonymous
	} else {
		DirectMessage::Signed
	};
	let request = Request {
		guild,
		user: user.id,
		username: Some(user.name.clone()),
		moderator: Some(invocation.user.id),
		action,
		lift,
		ends: None,
		duration,
		reason: options.string("reason").map(str::trim).filter(|reason| !reason.is_empty()).map(ToOwned::to_owned),
		evidence,
		message,
	};
	let outcome = invocation.bot.moderate(request).await.map_err(|error| match render::failed(deed, &error) {
		Some(text) => Failure::Told(text),
		None => error.into(),
	})?;
	let notes = Notes {
		is_notice_lost: outcome.notified == Some(false),
		is_image_lost: outcome.is_image_lost,
		has_log: settings.channels_logs_moderation.is_some(),
	};
	let text = render::done(deed, &outcome.case, settings.messages_moderation_reason_display, notes);
	invocation.answer(Answer::text(text).public(public)).await
}

fn evidence(attachment: &Attachment) -> Result<Evidence> {
	let filename = match attachment.content_type.as_deref() {
		Some("image/png") => "evidence.png",
		Some("image/jpeg") => "evidence.jpg",
		Some("image/gif") => "evidence.gif",
		Some("image/webp") => "evidence.webp",
		_ => return Err(Failure::Told(render::bad_evidence())),
	};
	if attachment.size > MAXIMUM_EVIDENCE {
		return Err(Failure::Told(render::bad_evidence()));
	}
	Ok(Evidence { url: attachment.url.clone(), filename })
}

impl Invocation {
	/// Why this member cannot do this to that user.
	fn refusal(&self, action: &Action, options: &Options) -> Result<Option<Refusal>> {
		let user = options.user("user").context("a required option is missing")?.id;
		if user == self.user.id {
			return Ok(Some(Refusal::Yourself));
		}
		if user == self.bot.me {
			return Ok(Some(Refusal::Skyra));
		}
		let id = self.guild()?;
		let roles = options.member(user).map(|member| &*member.roles);
		// Discord compares the roles for these. The others only need a permission.
		let needs_rank = matches!(
			action.kind(),
			CaseKind::Ban | CaseKind::Softban | CaseKind::Kick | CaseKind::Timeout | CaseKind::SetNickname
		);
		self.bot
			.store
			.read(id, |guild| {
				let permissions = guild.permissions(self.user.id, &self.roles);
				// Discord also accepts these from a channel, but they act on the
				// whole server. Without them, the server allowed the command.
				let (asked, needed) = match action {
					Action::RoleAdd(_) | Action::RoleRemove(_) => (Permissions::MANAGE_ROLES, Permissions::empty()),
					Action::VoiceMute => (Permissions::MUTE_MEMBERS, Permissions::empty()),
					Action::VoiceKick => (Permissions::MUTE_MEMBERS, Permissions::MOVE_MEMBERS),
					_ => (Permissions::empty(), Permissions::empty()),
				};
				let missing = (asked | needed) - permissions;
				if self.permissions.contains(asked) && !missing.is_empty() {
					return Some(Refusal::Lacks(missing));
				}
				let is_owner = guild.meta.owner_id == self.user.id;
				if guild.meta.owner_id == user {
					return Some(Refusal::Owner);
				}
				if let Some(roles) = roles {
					if needs_rank && guild.me.as_ref().is_some_and(|me| !guild.outranks(&me.roles, roles)) {
						return Some(Refusal::AboveSkyra);
					}
					if !is_owner && !guild.outranks(&self.roles, roles) {
						return Some(Refusal::AboveYou);
					}
				}
				if let Action::RoleAdd(role) | Action::RoleRemove(role) = action {
					if role.cast() == id {
						return Some(Refusal::EveryoneRole);
					}
					if !is_owner && !guild.outranks(&self.roles, &[*role]) {
						return Some(Refusal::RoleAboveYou);
					}
				}
				None
			})
			.ok_or_else(|| Failure::Told(render::not_ready()))
	}
}
