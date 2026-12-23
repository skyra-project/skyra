use anyhow::Context;
use time::Duration;
use twilight_http::request::AuditLogReason;
use twilight_model::{
	application::command::Command,
	channel::ChannelType,
	guild::{Permissions, audit_log::AuditLogEventType},
};
use twilight_util::builder::command::{ChannelBuilder, StringBuilder};

use super::{
	Answer, Failure, Invocation, Result, guild_command,
	options::{Options, read_duration},
};
use crate::{
	moderation::error_code,
	render::{
		commands::{lacks, member_lacks},
		tools as render,
	},
};

const TYPES: [ChannelType; 5] = [
	ChannelType::GuildText,
	ChannelType::GuildVoice,
	ChannelType::GuildStageVoice,
	ChannelType::GuildForum,
	ChannelType::GuildMedia,
];
const MAXIMUM: Duration = Duration::hours(6);
const NEEDED: Permissions = Permissions::VIEW_CHANNEL.union(Permissions::MANAGE_CHANNELS);

pub fn definition() -> Command {
	let duration = "The time between messages, for example 30s. At most 6 hours, use \"off\" to remove it.";
	guild_command("slowmode", "Set how often members can send messages in a channel.", Permissions::MANAGE_CHANNELS)
		.option(StringBuilder::new("duration", duration).max_length(50).required(true))
		.option(
			ChannelBuilder::new("channel", "The channel to change. Defaults to the current one.").channel_types(TYPES),
		)
		.build()
}

pub async fn run(invocation: &mut Invocation, options: &Options) -> Result {
	let bot = invocation.bot.clone();
	let guild = invocation.guild()?;
	let current = invocation.channel.context("a guild command has no channel")?;
	let channel = options.channel("channel").unwrap_or(current);
	let kind = bot.store.read(guild, |guild| guild.channels.get(&channel).map(|channel| channel.kind)).flatten();
	if kind.is_some_and(|kind| !TYPES.contains(&kind)) {
		return Err(Failure::Told(render::no_slowmode()));
	}
	// Discord only looks at the channel where the command is used.
	let missing = NEEDED - options.channel_permissions("channel").unwrap_or(NEEDED);
	if channel != current && !missing.is_empty() {
		return Err(Failure::Told(member_lacks(missing, channel)));
	}
	invocation.check_own_permissions(channel, NEEDED)?;

	let text = options.string("duration").context("a required option is missing")?;
	let length = match text.trim() {
		text if text.eq_ignore_ascii_case("off") => Duration::ZERO,
		text => read_duration(text, Duration::ZERO, MAXIMUM)?,
	};
	// Rounded up, so that something short does not turn it off.
	let seconds = u16::try_from((length.whole_milliseconds() + 999) / 1000)?;
	invocation.defer(false).await?;
	bot.on_behalf(guild, AuditLogEventType::ChannelUpdate, channel.get(), invocation.user.id);
	let reason = render::reason("Slowmode set", &invocation.user);
	let request = bot.http.update_channel(channel).rate_limit_per_user(seconds).reason(&reason);
	request.await.map_err(|error| match error_code(&error) {
		Some(50_001 | 50_013) => Failure::Told(lacks(NEEDED, channel)),
		_ => error.into(),
	})?;
	invocation.answer(Answer::text(render::slowmode(channel, Duration::seconds(seconds.into())))).await
}
