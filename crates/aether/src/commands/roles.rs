//! The commands for the settings about roles that `/conf` cannot show.

use std::sync::LazyLock;

use aether_db::settings::{ReactionRole, RoleRefusal, UniqueRoleSet};
use anyhow::Context;
use regex::Regex;
use twilight_model::{
	application::command::Command,
	channel::ChannelType,
	guild::Permissions,
	id::{
		Id,
		marker::{ChannelMarker, MessageMarker, RoleMarker, UserMarker},
	},
};
use twilight_util::builder::command::{
	ChannelBuilder, IntegerBuilder, RoleBuilder, StringBuilder, SubCommandBuilder, UserBuilder,
};

use super::{
	Answer, Choice, Failure, Invocation, Result, conf, guild_command,
	options::{Options, read_message},
};
use crate::{
	moderation::{Action, Restriction, error_code},
	render::{commands as render_commands, moderation as render_moderation, roles as render},
	roles::SetupError,
	settings::{Editor, is_emoji, is_same_emoji, refuse_role},
};

/// How many reaction roles a page has.
const PAGE: usize = 15;

const PERMISSIONS: Permissions = Permissions::MANAGE_GUILD.union(Permissions::MANAGE_ROLES);

pub fn definitions() -> Vec<Command> {
	let name = || StringBuilder::new("name", "The name of the set.").autocomplete(true);
	let roles = || StringBuilder::new("roles", "The roles, mention one or more.").required(true);
	let user = || UserBuilder::new("user", "The user, who may have left the server.").required(true);
	let sticky = || RoleBuilder::new("role", "The sticky role.").required(true);
	let types = Restriction::ALL.map(|restriction| {
		let kind = Action::Restriction(restriction).kind();
		(render_moderation::title(kind, false, false), kind as i64)
	});
	vec![
		guild_command("role-sets", "Manage sets of roles of which members can only have one.", PERMISSIONS)
			.option(
				SubCommandBuilder::new("add", "Add roles to a set, creating it if it does not exist.")
					.option(name().required(true).max_length(100))
					.option(roles()),
			)
			.option(
				SubCommandBuilder::new("remove", "Remove roles from a set.")
					.option(name().required(true))
					.option(roles()),
			)
			.option(SubCommandBuilder::new("reset", "Delete a set, or all of them.").option(name()))
			.option(SubCommandBuilder::new("list", "View the sets and their roles."))
			.build(),
		guild_command("sticky-roles", "Manage the roles a user gets back when they rejoin the server.", PERMISSIONS)
			.option(SubCommandBuilder::new("add", "Add a sticky role to a user.").option(user()).option(sticky()))
			.option(
				SubCommandBuilder::new("remove", "Remove a sticky role from a user.").option(user()).option(sticky()),
			)
			.option(SubCommandBuilder::new("reset", "Remove all the sticky roles from a user.").option(user()))
			.option(SubCommandBuilder::new("show", "View the sticky roles of a user.").option(user()))
			.build(),
		guild_command("reaction-roles", "Manage the roles members get by reacting to messages.", PERMISSIONS)
			.option(
				SubCommandBuilder::new("add", "Give a role when members react to a message, or to any in a channel.")
					.option(RoleBuilder::new("role", "The role to give.").required(true))
					.option(StringBuilder::new("emoji", "The emoji members have to react with.").required(true))
					.option(StringBuilder::new(
						"message",
						"The message to react to. Use its link, or its ID with \"channel\".",
					))
					.option(
						ChannelBuilder::new(
							"channel",
							"The channel of the message, or on its own, for all of its messages.",
						)
						.channel_types([ChannelType::GuildText, ChannelType::GuildAnnouncement]),
					),
			)
			.option(SubCommandBuilder::new("remove", "Remove a reaction role.").option(
				StringBuilder::new("reaction-role", "The reaction role to remove.").autocomplete(true).required(true),
			))
			.option(SubCommandBuilder::new("reset", "Remove all the reaction roles."))
			.option(SubCommandBuilder::new("show", "View the reaction roles."))
			.build(),
		guild_command("setup", "Set up the features that need a role.", PERMISSIONS | Permissions::MANAGE_CHANNELS)
			.option(
				SubCommandBuilder::new("restriction-role", "Set the role used by a restriction, or create one.")
					.option(IntegerBuilder::new("type", "The type of restriction.").choices(types).required(true))
					.option(RoleBuilder::new("role", "The role to use. Leave empty to create one.")),
			)
			.build(),
	]
}

impl Invocation {
	/// Discord lets a server give the command to anyone, so the permission has
	/// to be checked again. The one in a channel is not about giving roles.
	pub(super) fn require(&self, permissions: Permissions) -> Result {
		let has = self.bot.store.read(self.guild()?, |guild| guild.permissions(self.user.id, &self.roles));
		let missing = permissions - has.ok_or_else(|| Failure::Told(render_commands::not_ready()))?;
		if missing.is_empty() { Ok(()) } else { Err(Failure::Told(render::missing_permissions(missing))) }
	}

	/// Checks that both the member and Skyra may give the roles. Those that no
	/// longer exist do not matter.
	fn check_roles(&self, roles: &[Id<RoleMarker>]) -> Result {
		let editor = Editor { user: self.user.id, roles: &self.roles };
		let refusal = self.bot.store.read(self.guild()?, |guild| {
			let mut roles = roles.iter().filter_map(|id| Some((*id, guild.roles.get(id)?)));
			roles.find_map(|(id, role)| Some((id, refuse_role(guild, editor, id, role)?)))
		});
		match refusal.ok_or_else(|| Failure::Told(render_commands::not_ready()))? {
			Some((role, refusal)) => Err(Failure::Told(render::refused(role, refusal))),
			None => Ok(()),
		}
	}

	/// Checks that the member may take the roles from someone.
	fn check_taken_roles(&self, roles: &[Id<RoleMarker>]) -> Result {
		let above = self.bot.store.read(self.guild()?, |guild| {
			let is_owner = guild.meta.owner_id == self.user.id;
			let mut roles = roles.iter().filter(|role| guild.roles.contains_key(role));
			roles.find(|role| !is_owner && !guild.outranks(&self.roles, &[**role])).copied()
		});
		match above.ok_or_else(|| Failure::Told(render_commands::not_ready()))? {
			Some(role) => Err(Failure::Told(render::refused(role, RoleRefusal::AboveUser))),
			None => Ok(()),
		}
	}

	/// Keeps the roles that exist.
	fn existing(&self, roles: impl Iterator<Item = Id<RoleMarker>>) -> Result<Vec<Id<RoleMarker>>> {
		let existing = self
			.bot
			.store
			.read(self.guild()?, |guild| roles.filter(|role| guild.roles.contains_key(role)).collect::<Vec<_>>());
		existing.ok_or_else(|| Failure::Told(render_commands::not_ready()))
	}
}

pub async fn role_sets(invocation: &mut Invocation, options: &Options) -> Result {
	if options.subcommand.as_deref() != Some("list") {
		invocation.require(Permissions::MANAGE_ROLES)?;
	}
	let bot = invocation.bot.clone();
	let mut settings = bot.settings.edit(invocation.guild()?).await?;
	let sets = &mut settings.roles_unique_role_sets;
	let name = options.string("name").map(str::trim).filter(|name| !name.is_empty());
	let position = name.and_then(|name| sets.iter().position(|set| &*set.name == name));
	let unknown = |name| Failure::Told(render::unknown_set(name));
	let named = || name.context("a required option is missing");

	let text = match options.subcommand.as_deref() {
		Some("add") => {
			let (name, roles) = (named()?, mentioned(invocation, options)?);
			let mut changed = sets.to_vec();
			let set = match position {
				Some(position) => &mut changed[position],
				None => {
					changed.push(UniqueRoleSet { name: name.into(), roles: [].into_iter().collect() });
					changed.last_mut().context("a set was just added")?
				}
			};
			for role in &roles {
				set.roles.add(*role);
			}
			// Whoever gets one of them loses the others.
			invocation.check_roles(&set.roles)?;
			let text = render::set_changed(name, &invocation.existing(set.roles.iter().copied())?);
			*sets = changed.into_iter().collect();
			text
		}
		Some("remove") => {
			let (name, roles) = (named()?, mentioned(invocation, options)?);
			let mut changed = sets.to_vec();
			let set = &mut changed[position.ok_or_else(|| unknown(name))?];
			if !set.roles.retain(|role| !roles.contains(role)) {
				return Err(Failure::Told(render::not_in_set(name)));
			}
			let text = render::set_changed(name, &invocation.existing(set.roles.iter().copied())?);
			*sets = changed.into_iter().filter(|set| !set.roles.is_empty()).collect();
			text
		}
		Some("reset") => match name {
			_ if sets.is_empty() => return Err(Failure::Told(render::no_sets())),
			Some(name) => {
				position.ok_or_else(|| unknown(name))?;
				sets.retain(|set| &*set.name != name);
				render::set_deleted(name)
			}
			None => {
				*sets = [].into_iter().collect();
				render::sets_deleted()
			}
		},
		Some("list") => {
			let mut shown = Vec::new();
			for set in sets.iter() {
				shown.push((&*set.name, invocation.existing(set.roles.iter().copied())?));
			}
			if shown.is_empty() {
				return Err(Failure::Told(render::no_sets()));
			}
			let card = render::sets(&shown);
			return invocation.answer(Answer::card(card)).await;
		}
		_ => return Err(anyhow::anyhow!("/role-sets has an unknown subcommand").into()),
	};
	settings.save().await?;
	invocation.answer(Answer::text(text)).await
}

/// The roles that a member wrote in one option.
fn mentioned(invocation: &Invocation, options: &Options) -> Result<Vec<Id<RoleMarker>>> {
	static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+").expect("it is valid"));
	let ids = ID.find_iter(options.string("roles").unwrap_or_default()).filter_map(|id| id.as_str().parse().ok());
	let roles = invocation.existing(ids)?;
	if roles.is_empty() { Err(Failure::Told(render::no_roles())) } else { Ok(roles) }
}

pub async fn sticky_roles(invocation: &mut Invocation, options: &Options) -> Result {
	if options.subcommand.as_deref() != Some("show") {
		invocation.require(Permissions::MANAGE_ROLES)?;
	}
	let user = options.user("user").context("a required option is missing")?;
	let role = || options.role("role").context("a required option is missing");
	let bot = invocation.bot.clone();
	let mut settings = bot.settings.edit(invocation.guild()?).await?;
	let sticky = settings.sticky_roles.iter().find(|sticky| sticky.user == user.id);
	let roles = sticky.map(|sticky| sticky.roles.to_vec()).unwrap_or_default();

	let text = match options.subcommand.as_deref() {
		Some("add") => {
			let role = role()?;
			invocation.check_roles(&[role])?;
			if !settings.set_sticky(user.id, role, true) {
				return Err(Failure::Told(render::already_sticky(&user.name, role)));
			}
			render::sticky_added(&user.name, role)
		}
		Some("remove") => {
			let role = role()?;
			invocation.check_taken_roles(&[role])?;
			if !settings.set_sticky(user.id, role, false) {
				return Err(Failure::Told(render::not_sticky(&user.name, Some(role))));
			}
			render::sticky_removed(&user.name, role)
		}
		Some("reset") => {
			invocation.check_taken_roles(&roles)?;
			if !settings.sticky_roles.retain(|sticky| sticky.user != user.id) {
				return Err(Failure::Told(render::not_sticky(&user.name, None)));
			}
			render::sticky_reset(&user.name)
		}
		Some("show") => {
			let roles = invocation.existing(roles.into_iter())?;
			if roles.is_empty() { render::not_sticky(&user.name, None) } else { render::sticky(&user.name, &roles) }
		}
		_ => return Err(anyhow::anyhow!("/sticky-roles has an unknown subcommand").into()),
	};
	settings.save().await?;
	invocation.answer(Answer::text(text)).await
}

pub async fn reaction_roles(invocation: &mut Invocation, options: &Options) -> Result {
	if options.subcommand.as_deref() != Some("show") {
		invocation.require(Permissions::MANAGE_ROLES)?;
	}
	let guild = invocation.guild()?;
	let bot = invocation.bot.clone();
	let text = match options.subcommand.as_deref() {
		Some("add") => {
			let role = options.role("role").context("a required option is missing")?;
			invocation.check_roles(&[role])?;
			let emoji = conf::parse_emoji(options.string("emoji").unwrap_or_default().trim());
			if !is_emoji(&emoji) {
				return Err(Failure::Told(render::unknown_emoji()));
			}
			invocation.defer(false).await?;
			let (channel, message) = target(invocation, options).await?;
			let entry = ReactionRole { channel, emoji: emoji.into(), message, role };
			let mut settings = bot.settings.edit(guild).await?;
			// Only the first one for a reaction would work, whatever its role is.
			let is_taken = settings.reaction_roles.iter().any(|other| {
				(other.channel, other.message) == (entry.channel, entry.message)
					&& is_same_emoji(&other.emoji, &entry.emoji)
			});
			if is_taken || !settings.reaction_roles.add(entry.clone()) {
				return Err(Failure::Told(render::reaction_exists()));
			}
			settings.save().await?;
			render::reaction_added(guild, &entry)
		}
		Some("remove") => {
			let id = options.string("reaction-role").unwrap_or_default();
			let mut settings = bot.settings.edit(guild).await?;
			let entry = settings.reaction_roles.iter().find(|entry| render::reaction_id(entry) == id).cloned();
			let entry = entry.ok_or_else(|| Failure::Told(render::unknown_reaction()))?;
			settings.reaction_roles.retain(|other| *other != entry);
			settings.save().await?;
			render::reaction_removed(guild, &entry)
		}
		Some("reset") => {
			let mut settings = bot.settings.edit(guild).await?;
			if !settings.reaction_roles.retain(|_| false) {
				return Err(Failure::Told(render::no_reactions()));
			}
			settings.save().await?;
			render::reactions_removed()
		}
		Some("show") => {
			let card = reactions(invocation, invocation.user.id, 0).await?;
			return invocation.answer(Answer::card(card).public(true)).await;
		}
		_ => return Err(anyhow::anyhow!("/reaction-roles has an unknown subcommand").into()),
	};
	invocation.answer(Answer::text(text)).await
}

/// The channel to watch, and the message in it unless it is about all of them.
async fn target(invocation: &Invocation, options: &Options) -> Result<(Id<ChannelMarker>, Option<Id<MessageMarker>>)> {
	let unknown = || Failure::Told(render::unknown_message());
	let selected = options.channel("channel");
	let Some(text) = options.string("message") else {
		return Ok((selected.ok_or_else(|| Failure::Told(render::no_target()))?, None));
	};
	let (channel, message) = read_message(text).ok_or_else(unknown)?;
	let channel = channel.or(selected).or(invocation.channel).ok_or_else(unknown)?;

	// Its text is not shown, but the member must not learn that it exists.
	let permissions = invocation
		.bot
		.store
		.read(invocation.guild()?, |guild| guild.permissions_in(invocation.user.id, &invocation.roles, channel));
	if !permissions.flatten().is_some_and(|permissions| permissions.contains(Permissions::VIEW_CHANNEL)) {
		return Err(unknown());
	}
	match invocation.bot.http.message(channel, message).await {
		Ok(_) => Ok((channel, Some(message))),
		Err(error) if matches!(error_code(&error), Some(10_003 | 10_008 | 50_001 | 50_013)) => Err(unknown()),
		Err(error) => Err(error.into()),
	}
}

async fn reactions(
	invocation: &Invocation,
	owner: Id<UserMarker>,
	page: usize,
) -> Result<Vec<twilight_model::channel::message::Component>> {
	let guild = invocation.guild()?;
	let settings = invocation.bot.settings.get(guild).await?;
	let pages = settings.reaction_roles.len().div_ceil(PAGE);
	// Some may have been removed since the last page.
	let page = page.min(pages.saturating_sub(1));
	let entries = settings.reaction_roles.chunks(PAGE).nth(page);
	let entries = entries.ok_or_else(|| Failure::Told(render::no_reactions()))?;
	Ok(render::reactions(guild, entries, owner, page, pages))
}

/// `id` is what `render` put in the button, without `reaction-roles:`.
pub async fn press(invocation: &mut Invocation, id: &str) -> Result {
	let (owner, page) = id.split_once(':').context("a button has an incomplete ID")?;
	let owner = owner.parse::<Id<UserMarker>>()?;
	if owner != invocation.user.id {
		return Err(Failure::Told(render_commands::not_yours()));
	}
	let card = reactions(invocation, owner, page.parse()?).await?;
	invocation.update(card).await
}

pub async fn setup(invocation: &mut Invocation, options: &Options) -> Result {
	let permissions = Permissions::MANAGE_ROLES | Permissions::MANAGE_CHANNELS;
	invocation.require(permissions)?;
	let guild = invocation.guild()?;
	let kind = options.integer("type").context("a required option is missing")?;
	let restriction = Restriction::ALL.into_iter().find(|other| Action::Restriction(*other).kind() as i64 == kind);
	let restriction = restriction.context("/setup has an unknown type")?;
	let selected = options.role("role");
	if let Some(role) = selected {
		invocation.check_roles(&[role])?;
		// It is taken from the members who have it.
		let previous = restriction.role(&*invocation.bot.settings.get(guild).await?);
		invocation.check_taken_roles(previous.as_slice())?;
	}
	let bot = invocation.bot.clone();
	let missing = bot.store.read(guild, |guild| {
		guild.me.as_ref().map(|me| Permissions::MANAGE_ROLES - guild.permissions(bot.me, &me.roles))
	});
	if missing.flatten().is_some_and(|missing| !missing.is_empty()) {
		return Err(Failure::Told(render::skyra_needs_manage_roles()));
	}

	invocation.defer(false).await?;
	let reason = render::setup_reason(&invocation.user);
	let setup = bot.set_up_restriction(guild, restriction, selected, &reason).await.map_err(|error| match error {
		SetupError::InUse(role) => Failure::Told(render::refused(role, RoleRefusal::InUse)),
		SetupError::Shared => Failure::Told(render::shared_role()),
		SetupError::TooManyRoles => Failure::Told(render::too_many_roles()),
		SetupError::Other(error) => error.into(),
	})?;
	invocation.answer(Answer::text(render::set_up(&setup))).await
}

pub async fn complete(invocation: &Invocation, command: &str, options: &Options) -> Result<Vec<Choice>> {
	let (Some((_, text)), Some(id)) = (options.focused(), invocation.guild) else { return Ok(Vec::new()) };
	let settings = invocation.bot.settings.get(id).await?;
	let choices: Vec<Choice> = if command == "role-sets" {
		settings.roles_unique_role_sets.iter().map(|set| (set.name.to_string(), set.name.to_string())).collect()
	} else {
		let choices = invocation.bot.store.read(id, |guild| {
			let entries = settings.reaction_roles.iter();
			entries.map(|entry| (render::reaction_choice(guild, entry), render::reaction_id(entry))).collect()
		});
		choices.unwrap_or_default()
	};
	Ok(choices.into_iter().filter(conf::matches(text)).collect())
}
