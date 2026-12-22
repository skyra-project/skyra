//! The commands that only look something up.

use std::cmp::Reverse;

use aether_store::Guild;
use anyhow::Context;
use twilight_model::{
	application::{
		command::{Command, CommandType},
		interaction::InteractionContextType,
	},
	guild::Permissions,
	id::{Id, marker::RoleMarker},
};
use twilight_util::builder::command::{BooleanBuilder, CommandBuilder, IntegerBuilder, RoleBuilder, UserBuilder};

use super::{Answer, Failure, Invocation, Result, guild_command, options::Options};
use crate::render::{commands::not_ready, info as render};

pub const INSPECT: &str = "Inspect Permissions";
pub const GET_INFORMATION: &str = "Get Information";

const SIZES: [u16; 9] = [16, 32, 64, 128, 256, 512, 1024, 2048, 4096];
const DEFAULT_SIZE: u16 = 2048;

/// What moderators can do that others cannot.
const MODERATION: Permissions = Permissions::MANAGE_CHANNELS
	.union(Permissions::MANAGE_ROLES)
	.union(Permissions::CREATE_GUILD_EXPRESSIONS)
	.union(Permissions::MANAGE_GUILD_EXPRESSIONS)
	.union(Permissions::MANAGE_WEBHOOKS)
	.union(Permissions::MANAGE_GUILD)
	.union(Permissions::KICK_MEMBERS)
	.union(Permissions::BAN_MEMBERS)
	.union(Permissions::MODERATE_MEMBERS)
	.union(Permissions::MENTION_EVERYONE)
	.union(Permissions::MANAGE_MESSAGES)
	.union(Permissions::MANAGE_NICKNAMES)
	.union(Permissions::MANAGE_THREADS)
	.union(Permissions::CREATE_EVENTS)
	.union(Permissions::MANAGE_EVENTS)
	.union(Permissions::VIEW_AUDIT_LOG)
	.union(Permissions::MUTE_MEMBERS)
	.union(Permissions::DEAFEN_MEMBERS)
	.union(Permissions::MOVE_MEMBERS);

/// What Skyra needs for all of her features. She can only deny to others what
/// she has herself, which `/lockdown` and `/restrict` do.
const INVITED: Permissions = Permissions::ADD_REACTIONS
	.union(Permissions::ATTACH_FILES)
	.union(Permissions::BAN_MEMBERS)
	.union(Permissions::CONNECT)
	.union(Permissions::CREATE_PRIVATE_THREADS)
	.union(Permissions::CREATE_PUBLIC_THREADS)
	.union(Permissions::EMBED_LINKS)
	.union(Permissions::KICK_MEMBERS)
	.union(Permissions::MANAGE_CHANNELS)
	.union(Permissions::MANAGE_MESSAGES)
	.union(Permissions::MANAGE_NICKNAMES)
	.union(Permissions::MANAGE_ROLES)
	.union(Permissions::MANAGE_THREADS)
	.union(Permissions::MODERATE_MEMBERS)
	.union(Permissions::MOVE_MEMBERS)
	.union(Permissions::MUTE_MEMBERS)
	.union(Permissions::READ_MESSAGE_HISTORY)
	.union(Permissions::SEND_MESSAGES)
	.union(Permissions::SEND_MESSAGES_IN_THREADS)
	.union(Permissions::USE_EXTERNAL_EMOJIS)
	.union(Permissions::USE_EXTERNAL_STICKERS)
	.union(Permissions::VIEW_AUDIT_LOG)
	.union(Permissions::VIEW_CHANNEL);

/// With their categories on the website.
pub fn definitions() -> [(&'static str, Command); 8] {
	let command = |name, description| {
		CommandBuilder::new(name, description, CommandType::ChatInput).contexts([InteractionContextType::Guild])
	};
	let menu = |name| CommandBuilder::new(name, "", CommandType::User).contexts([InteractionContextType::Guild]);
	let sizes = SIZES.map(|size| (format!("{size}px"), i64::from(size)));
	let list_missing = "Whether to also list what they can't do. Defaults to no.";
	[
		(
			"Moderation",
			guild_command("permissions", "See what a member can do in this server.", Permissions::MANAGE_GUILD)
				.option(UserBuilder::new("user", "The member. Defaults to you."))
				.option(BooleanBuilder::new(
					"list-all",
					"Whether to also list what isn't about moderation. Defaults to no.",
				))
				.option(BooleanBuilder::new("list-missing", list_missing))
				.option(BooleanBuilder::new("show", "Whether everyone can see the answer. Defaults to no."))
				.build(),
		),
		("Moderation", menu(INSPECT).default_member_permissions(Permissions::MANAGE_GUILD).build()),
		("Management", command("guild-info", "View information about this server.").build()),
		(
			"Management",
			command("role-info", "View information about a role.")
				.option(RoleBuilder::new("role", "The role to view. Defaults to your highest role."))
				.build(),
		),
		(
			"Tools",
			command("avatar", "View a user's avatar in full size.")
				.option(UserBuilder::new("user", "The user to get the avatar of. Defaults to you."))
				.option(
					IntegerBuilder::new("size", "The size of the image. Defaults to 2048px.")
						.choices(sizes.iter().map(|(name, size)| (&**name, *size))),
				)
				.build(),
		),
		(
			"Tools",
			command("whois", "View information about a user.")
				.option(UserBuilder::new("user", "The user to view.").required(true))
				.build(),
		),
		("Tools", menu(GET_INFORMATION).build()),
		(
			"General",
			CommandBuilder::new(
				"info",
				"View information about me, and get links to add me or find help.",
				CommandType::ChatInput,
			)
			.contexts([InteractionContextType::Guild, InteractionContextType::BotDm])
			.build(),
		),
	]
}

pub async fn permissions(invocation: &mut Invocation, options: &Options) -> Result {
	let user = options.target().or_else(|| options.user("user")).unwrap_or(&invocation.user);
	let roles = match options.member(user.id) {
		Some(member) => &member.roles,
		None if user.id == invocation.user.id => &invocation.roles,
		None => return Err(Failure::Told(render::not_a_member(&user.name))),
	};
	let has = read(invocation, |guild| guild.permissions(user.id, roles))?;
	let listed = if options.boolean("list-all") == Some(true) { Permissions::all() } else { MODERATION };
	let missing = (options.boolean("list-missing") == Some(true)).then(|| listed - has);
	let answer = Answer::card(render::permissions(user, has, has & listed, missing));
	invocation.answer(answer.public(options.boolean("show") == Some(true))).await
}

pub async fn whois(invocation: &mut Invocation, options: &Options) -> Result {
	let user = options.target().or_else(|| options.user("user")).context("a required option is missing")?;
	let member = options.member(user.id);
	let mut roles = member.map(|member| member.roles.clone()).unwrap_or_default();
	let key = read(invocation, |guild| {
		sort(guild, &mut roles);
		guild.permissions(user.id, &roles)
	})?;
	let key = if key.contains(Permissions::ADMINISTRATOR) { key } else { key & MODERATION };
	let member = member.map(|member| render::Member {
		joined_at: member.joined_at,
		boosting_since: member.premium_since,
		roles: &roles,
		permissions: key,
	});
	invocation.answer(Answer::card(render::user(user, member))).await
}

pub async fn avatar(invocation: &mut Invocation, options: &Options) -> Result {
	let user = options.user("user").unwrap_or(&invocation.user);
	let size = options.integer("size").and_then(|size| size.try_into().ok()).unwrap_or(DEFAULT_SIZE);
	let card = render::avatar(user, size).ok_or_else(|| Failure::Told(render::no_avatar(&user.name)))?;
	invocation.answer(Answer::card(card).public(true)).await
}

pub async fn guild(invocation: &mut Invocation) -> Result {
	let card = read(invocation, |guild| {
		let mut roles = guild.roles.keys().copied().filter(|role| role.cast() != guild.id).collect::<Vec<_>>();
		sort(guild, &mut roles);
		render::guild(guild, &roles)
	})?;
	invocation.answer(Answer::card(card).public(true)).await
}

pub async fn role(invocation: &mut Invocation, options: &Options) -> Result {
	let everyone = invocation.guild()?.cast();
	let card = read(invocation, |guild| {
		let highest = || guild.highest_role(&invocation.roles).map(|(id, _)| id);
		let id = options.role("role").or_else(highest).unwrap_or(everyone);
		let role = guild.roles.get(&id)?;
		let below = guild.roles.keys().filter(|other| guild.outranks(&[id], &[**other])).count();
		Some(render::role(id, role, id == everyone, below, guild.roles.len() - 1))
	})?;
	let card = card.ok_or_else(|| Failure::Told(not_ready()))?;
	invocation.answer(Answer::card(card).public(true)).await
}

pub async fn skyra(invocation: &mut Invocation) -> Result {
	let bot = &invocation.bot;
	let mut numbers = render::Numbers::default();
	for guild in bot.store.guild_ids() {
		bot.store.read(guild, |guild| {
			numbers.servers += 1;
			numbers.members += guild.meta.member_count;
			numbers.channels += guild.channels.len() as u64;
		});
	}
	let invite = format!(
		"https://discord.com/oauth2/authorize?client_id={}&scope=bot+applications.commands&permissions={}",
		invocation.application,
		INVITED.bits()
	);
	invocation.answer(Answer::card(render::skyra(&numbers, bot.started_at, invite))).await
}

fn read<T>(invocation: &Invocation, read: impl FnOnce(&Guild) -> T) -> Result<T> {
	invocation.bot.store.read(invocation.guild()?, read).ok_or_else(|| Failure::Told(not_ready()))
}

/// The highest first.
fn sort(guild: &Guild, roles: &mut [Id<RoleMarker>]) {
	// Of two at the same position, the older one is higher.
	roles.sort_by_key(|id| (Reverse(guild.roles.get(id).map(|role| role.position)), *id));
}
