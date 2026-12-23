//! The roles that members give themselves.

use std::cmp::Reverse;

use aether_db::settings::RoleRefusal;
use anyhow::Context;
use twilight_model::{
	application::{
		command::{Command, CommandType},
		interaction::InteractionContextType,
	},
	guild::Permissions,
	id::{Id, marker::RoleMarker},
};
use twilight_util::builder::command::{CommandBuilder, StringBuilder, SubCommandBuilder};

use super::{Answer, Choice, Failure, Invocation, Result, conf, options::Options};
use crate::{
	members::first_role,
	moderation::ModerationError,
	render::{commands::not_ready, roles as render},
	roles::others_of_sets,
};

pub fn definition() -> Command {
	let toggle = StringBuilder::new("role", "The public role to get or drop.").required(true).autocomplete(true);
	CommandBuilder::new("roles", "Get or drop the public roles of this server.", CommandType::ChatInput)
		.contexts([InteractionContextType::Guild])
		.option(SubCommandBuilder::new("list", "View the public roles."))
		.option(SubCommandBuilder::new("toggle", "Get a public role, or drop it if you have it.").option(toggle))
		.build()
}

pub async fn run(invocation: &mut Invocation, options: &Options) -> Result {
	let roles = public_roles(invocation).await?;
	if roles.is_empty() {
		return Err(Failure::Told(render::no_public_roles()));
	}
	match options.subcommand.as_deref() {
		Some("list") => {
			let roles = roles.into_iter().map(|(id, _)| id).collect::<Vec<_>>();
			invocation.answer(Answer::card(render::public_roles(&roles)).public(true)).await
		}
		Some("toggle") => {
			// The ID when it comes from the menu.
			let text = options.string("role").context("a required option is missing")?.trim().to_lowercase();
			let role = roles.iter().find(|(id, name)| id.to_string() == text || name.to_lowercase() == text);
			let (role, _) = *role.ok_or_else(|| Failure::Told(render::not_public()))?;
			invocation.defer(false).await?;
			let answer = toggle(invocation, role).await?;
			invocation.answer(Answer::text(answer)).await
		}
		_ => Err(anyhow::anyhow!("/roles has an unknown subcommand").into()),
	}
}

async fn toggle(invocation: &Invocation, role: Id<RoleMarker>) -> Result<String> {
	let (bot, guild, user) = (&invocation.bot, invocation.guild()?, invocation.user.id);
	if !bot.has_permission(guild, Permissions::MANAGE_ROLES) {
		return Err(Failure::Told(render::skyra_needs_manage_roles()));
	}
	let refused = |role, error| match error {
		ModerationError::RoleAbove => Failure::Told(render::refused(role, RoleRefusal::AboveSkyra)),
		ModerationError::RoleManaged => Failure::Told(render::refused(role, RoleRefusal::NotAssignable)),
		ModerationError::RoleNotConfigured => Failure::Told(render::not_public()),
		ModerationError::Forbidden => Failure::Told(render::skyra_needs_manage_roles()),
		error => error.into(),
	};
	bot.check_role(guild, role).map_err(|error| refused(role, error))?;

	let settings = bot.settings.get(guild).await?;
	let _lock = bot.targets.lock(guild, user).await;
	let member = bot.member(guild, user).await?.context("a member who used a command is not one")?;
	if member.roles.contains(&role) {
		bot.set_role(guild, user, role, false, render::PUBLIC_ROLE).await.map_err(|error| refused(role, error))?;
		return Ok(render::public_role_dropped(role));
	}
	let mut taken = others_of_sets(&settings, role).into_iter().collect::<Vec<_>>();
	taken.retain(|other| member.roles.contains(other));
	let swap = bot.swap_roles(guild, user, (role, false), &taken, render::PUBLIC_ROLE).await;
	swap.map_err(|(role, error)| refused(role, error))?;

	let first = settings.roles_remove_initial.then(|| first_role(&settings, member.user.bot)).flatten();
	if let Some(first) = first.filter(|first| *first != role && !taken.contains(first) && member.roles.contains(first))
	{
		// They can have both, so this one may stay.
		match bot.set_role(guild, user, first, false, render::PUBLIC_ROLE).await {
			Ok(()) => taken.push(first),
			Err(error) => tracing::warn!(%guild, %error, "could not take a role for a public one"),
		}
	}
	Ok(render::public_role_given(role, &taken))
}

pub async fn complete(invocation: &Invocation, options: &Options) -> Result<Vec<Choice>> {
	let Some((_, text)) = options.focused() else { return Ok(Vec::new()) };
	let roles = public_roles(invocation).await?.into_iter().map(|(id, name)| (name, id.to_string()));
	Ok(roles.filter(conf::matches(text)).collect())
}

/// Those that exist, with their names, in the server's order.
async fn public_roles(invocation: &Invocation) -> Result<Vec<(Id<RoleMarker>, String)>> {
	let settings = invocation.bot.settings.get(invocation.guild()?).await?;
	let roles = invocation.bot.store.read(invocation.guild()?, |guild| {
		let roles = settings.roles_public.iter().filter_map(|id| Some((*id, guild.roles.get(id)?)));
		let mut roles = roles.collect::<Vec<_>>();
		roles.sort_unstable_by_key(|(id, role)| (Reverse(role.position), *id));
		roles.into_iter().map(|(id, role)| (id, role.name.to_string())).collect()
	});
	roles.ok_or_else(|| Failure::Told(not_ready()))
}
