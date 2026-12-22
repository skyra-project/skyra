use anyhow::Context;
use time::Duration;
use twilight_model::{
	application::command::Command,
	channel::ChannelType,
	guild::Permissions,
	id::{
		Id,
		marker::{ChannelMarker, RoleMarker},
	},
};
use twilight_util::builder::command::{BooleanBuilder, ChannelBuilder, RoleBuilder, StringBuilder};

use super::{Answer, Failure, Invocation, Result, guild_command, options::Options};
use crate::{
	lockdown::{LockdownError, Order, Place, Unknown},
	render::{
		commands::{member_lacks, not_ready},
		lockdown as render,
		tools::reason,
	},
};

const TYPES: [ChannelType; 10] = [
	ChannelType::GuildText,
	ChannelType::GuildAnnouncement,
	ChannelType::GuildForum,
	ChannelType::GuildMedia,
	ChannelType::GuildVoice,
	ChannelType::GuildStageVoice,
	ChannelType::GuildCategory,
	ChannelType::PublicThread,
	ChannelType::PrivateThread,
	ChannelType::AnnouncementThread,
];
const MINIMUM: Duration = Duration::seconds(30);
/// A month.
const MAXIMUM: Duration = Duration::seconds(2_628_000);

pub fn definition() -> Command {
	let description = "Lock or unlock a channel, a thread, a category or the whole server.";
	guild_command("lockdown", description, Permissions::MANAGE_CHANNELS | Permissions::MANAGE_ROLES)
		.option(
			StringBuilder::new("action", "Whether to lock or unlock.")
				.choices([("Lock", "lock"), ("Unlock", "unlock")])
				.required(true),
		)
		.option(RoleBuilder::new("role", "Who can no longer talk. Defaults to everyone."))
		.option(
			ChannelBuilder::new("channel", "What to lock or unlock. Defaults to this channel.").channel_types(TYPES),
		)
		.option(
			StringBuilder::new("duration", "How long to lock it, for example 30m or 2d. At most a month.")
				.max_length(50),
		)
		.option(BooleanBuilder::new("global", "Whether to lock or unlock the whole server instead of a channel."))
		.build()
}

fn needed(is_thread: bool) -> Permissions {
	Permissions::VIEW_CHANNEL
		| if is_thread { Permissions::MANAGE_THREADS } else { Permissions::MANAGE_CHANNELS | Permissions::MANAGE_ROLES }
}

pub async fn run(invocation: &mut Invocation, options: &Options) -> Result {
	let guild = invocation.guild()?;
	let current = invocation.channel.context("a guild command has no channel")?;
	let action = options.string("action").context("a required option is missing")?;
	let duration = options.duration("duration", MINIMUM, MAXIMUM)?;
	let role = options.role("role").unwrap_or(guild.cast());
	// A channel is the narrower choice.
	let channel = match options.channel("channel") {
		None if options.boolean("global") == Some(true) => None,
		channel => Some(channel.unwrap_or(current)),
	};
	let place = Place { guild, channel, role };

	let mut can_manage = true;
	if let Some(channel) = channel {
		let kind = options.channel_kind("channel").or_else(|| {
			invocation.bot.store.read(guild, |guild| guild.channels.get(&channel).map(|channel| channel.kind)).flatten()
		});
		let is_thread = kind.is_some_and(ChannelType::is_thread);
		let has = options.channel_permissions("channel").unwrap_or(invocation.permissions);
		let missing = needed(is_thread) - has;
		can_manage = missing.is_empty();
		// Discord only looks at the channel where the command is used, and not at
		// what a thread needs. A server may let others use the command there.
		if !can_manage && (channel != current || is_thread) {
			return Err(Failure::Told(member_lacks(missing, channel)));
		}
	} else {
		invocation.require(Permissions::MANAGE_ROLES)?;
		let user = invocation.user.id;
		let is_below = invocation.bot.store.read(guild, |guild| {
			role == guild.id.cast::<RoleMarker>()
				|| user == guild.meta.owner_id
				|| guild.outranks(&invocation.roles, &[role])
		});
		if !is_below.ok_or_else(|| Failure::Told(not_ready()))? {
			return Err(Failure::Told(render::role_not_below_yours()));
		}
	}
	invocation.defer(false).await?;

	let answer = if action == "lock" {
		let reason = reason("Locked", &invocation.user);
		let order = Order { by: invocation.user.id, reason: &reason };
		let done = invocation.bot.lock(place, order, duration).await.map_err(|error| failure(place, error))?;
		Answer::text(render::locked(place, done))
	} else {
		match unlock(invocation, place, Unknown::Ask).await {
			Err(LockdownError::Unknown) => Answer::card(render::confirm(place, can_manage)),
			result => {
				let failed = result.map_err(|error| failure(place, error))?;
				Answer::text(render::unlocked(place, &failed))
			}
		}
	};
	invocation.answer(answer).await
}

/// The answer to whether to unlock a channel that Skyra did not lock.
pub async fn press(invocation: &mut Invocation, id: &str) -> Result {
	let guild = invocation.guild()?;
	let ids = id.split(':').collect::<Vec<_>>();
	let (channel, role, could_manage) = match *ids {
		["cancel", channel] => {
			let text = render::left_alone(channel.parse()?);
			invocation.defer_update().await?;
			return invocation.answer(Answer::text(text)).await;
		}
		["unlock", channel, role, could_manage] => {
			(channel.parse::<Id<ChannelMarker>>()?, role.parse::<Id<RoleMarker>>()?, could_manage == "1")
		}
		_ => return Err(anyhow::anyhow!("a button has an incomplete ID").into()),
	};
	let place = Place { guild, channel: Some(channel), role };
	invocation.defer_update().await?;
	if could_manage {
		let has = invocation
			.bot
			.store
			.read(guild, |guild| guild.permissions_in(invocation.user.id, &invocation.roles, channel));
		let missing = needed(false) - has.flatten().unwrap_or(Permissions::empty());
		if !missing.is_empty() {
			return Err(Failure::Told(member_lacks(missing, channel)));
		}
	}
	let failed = unlock(invocation, place, Unknown::Unlock).await.map_err(|error| failure(place, error))?;
	invocation.answer(Answer::text(render::unlocked(place, &failed))).await
}

async fn unlock(
	invocation: &Invocation,
	place: Place,
	unknown: Unknown,
) -> Result<Vec<Id<ChannelMarker>>, LockdownError> {
	let reason = reason("Unlocked", &invocation.user);
	invocation.bot.unlock(place, Order { by: invocation.user.id, reason: &reason }, unknown).await
}

fn failure(place: Place, error: LockdownError) -> Failure {
	render::failed(place, &error).map_or_else(|| Failure::Unexpected(error.into()), Failure::Told)
}
