//! Which streams on Twitch Skyra posts about.

use std::collections::HashSet;

use aether_db::{StreamEvent, StreamNotification};
use anyhow::Context;
use twilight_model::{
	application::command::Command,
	channel::ChannelType,
	guild::Permissions,
	id::{Id, marker::ChannelMarker},
};
use twilight_util::builder::command::{ChannelBuilder, StringBuilder, SubCommandBuilder};

use super::{Answer, Failure, Invocation, Result, guild_command, options::Options};
use crate::{
	render::{commands::member_lacks, twitch as render},
	twitch::{Mentions, Streamer, Twitch, TwitchError},
};

/// How many a guild can have. Twitch limits them for all guilds together.
const MAXIMUM: usize = 100;
const NEEDED: Permissions = Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES);

pub fn definition() -> Command {
	let streamer = || StringBuilder::new("streamer", "The streamer's Twitch username.").max_length(100);
	let channel = || {
		ChannelBuilder::new("channel", "The channel the messages are posted in.")
			.channel_types([ChannelType::GuildText, ChannelType::GuildAnnouncement])
			.required(true)
	};
	let status = || {
		StringBuilder::new("status", "When to post the message.")
			.choices([("When the stream starts", "StreamOnline"), ("When the stream ends", "StreamOffline")])
			.required(true)
	};
	let message = StringBuilder::new("message", "The message to post. It can mention roles.").max_length(200);
	guild_command("twitch", "Manage the Twitch notifications of this server.", Permissions::MANAGE_GUILD)
		.option(
			SubCommandBuilder::new("add", "Post a message when a streamer goes online or offline.")
				.option(streamer().required(true))
				.option(channel())
				.option(status())
				.option(message),
		)
		.option(
			SubCommandBuilder::new("remove", "Stop posting messages for a streamer in a channel.")
				.option(streamer().required(true))
				.option(channel())
				.option(status()),
		)
		.option(
			SubCommandBuilder::new("reset", "Remove the notifications of a streamer, or all of them.")
				.option(streamer()),
		)
		.option(SubCommandBuilder::new("show", "View the notifications of this server.").option(streamer()))
		.build()
}

pub async fn run(invocation: &mut Invocation, options: &Options) -> Result {
	let bot = invocation.bot.clone();
	let guild = invocation.guild()?;
	let twitch = bot.twitch.as_ref().ok_or_else(|| Failure::Told(render::unavailable()))?;
	let subcommand = options.subcommand.as_deref().unwrap_or_default();
	invocation.defer(subcommand == "show").await?;
	let streamer = find(twitch, options).await?;
	let id = streamer.as_ref().map(|streamer| &*streamer.id);
	let name = streamer.as_ref().map(|streamer| &*streamer.display_name);

	let answer = match subcommand {
		"add" => {
			Answer::text(add(invocation, options, twitch, streamer.context("a required option is missing")?).await?)
		}
		"remove" => {
			let (channel, event) = target(options)?;
			let name = name.context("a required option is missing")?;
			match bot.remove_streams(twitch, guild, Some(channel), id, Some(event)).await? {
				0 => return Err(Failure::Told(render::not_there(name, channel, event))),
				_ => Answer::text(render::removed(name, channel, event)),
			}
		}
		"reset" => match bot.remove_streams(twitch, guild, None, id, None).await? {
			0 => return Err(Failure::Told(render::none(name))),
			count => Answer::text(render::reset(count)),
		},
		"show" => {
			let mut notifications = bot.database.guild_notifications(guild).await?;
			notifications.retain(|notification| id.is_none_or(|id| notification.streamer == id));
			if notifications.is_empty() {
				return Err(Failure::Told(render::none(name)));
			}
			let ids = notifications.iter().map(|notification| &*notification.streamer).collect::<HashSet<_>>();
			let streamers = twitch.streamers(&ids).await.map_err(failure)?;
			Answer::card(render::list(&notifications, &streamers)).public(true)
		}
		_ => return Err(anyhow::anyhow!("/twitch has an unknown subcommand").into()),
	};
	invocation.answer(answer).await
}

async fn add(invocation: &Invocation, options: &Options, twitch: &Twitch, streamer: Streamer) -> Result<String> {
	let (bot, guild) = (&invocation.bot, invocation.guild()?);
	let (channel, event) = target(options)?;
	let message = options.string("message").map(str::trim).filter(|message| !message.is_empty());

	// Skyra posts for them, so they must be able to do it themselves.
	let permissions = options.channel_permissions("channel").unwrap_or(Permissions::empty());
	let missing = NEEDED - permissions;
	if !missing.is_empty() {
		return Err(Failure::Told(member_lacks(missing, channel)));
	}
	let mentions = Mentions::of(message.unwrap_or_default());
	let is_mentionable =
		|role| bot.store.read(guild, |guild| guild.roles.get(role).is_some_and(|role| role.mentionable)) == Some(true);
	if !permissions.contains(Permissions::MENTION_EVERYONE)
		&& (mentions.everyone || !mentions.roles.iter().all(is_mentionable))
	{
		return Err(Failure::Told(render::not_allowed_to_mention(channel)));
	}
	invocation.check_own_permissions(channel, NEEDED)?;

	if bot.database.guild_notifications(guild).await?.len() >= MAXIMUM {
		return Err(Failure::Told(render::too_many(MAXIMUM)));
	}
	let notification = StreamNotification {
		guild_id: guild,
		channel_id: channel,
		streamer: streamer.id,
		event,
		message: message.map(ToOwned::to_owned),
	};
	let is_new = bot.add_stream(twitch, &notification).await.map_err(failure)?;
	let text = if is_new { render::added } else { render::exists }(&streamer.display_name, channel, event);
	if !is_new {
		return Err(Failure::Told(text));
	}
	let has_ping = mentions.everyone || !mentions.roles.iter().all(is_mentionable);
	let is_lost = has_ping && invocation.check_own_permissions(channel, Permissions::MENTION_EVERYONE).is_err();
	Ok(if is_lost { render::without_ping(&text) } else { text })
}

fn target(options: &Options) -> Result<(Id<ChannelMarker>, StreamEvent)> {
	let channel = options.channel("channel").context("a required option is missing")?;
	let event = match options.string("status") {
		Some("StreamOnline") => StreamEvent::Started,
		Some("StreamOffline") => StreamEvent::Ended,
		_ => return Err(Failure::Told(render::unknown_status())),
	};
	Ok((channel, event))
}

/// `None` if the member left it out.
async fn find(twitch: &Twitch, options: &Options) -> Result<Option<Streamer>> {
	let Some(text) = options.string("streamer") else { return Ok(None) };
	// They may paste the address of the channel.
	let login = text.trim().trim_end_matches('/').rsplit('/').next().unwrap_or_default().trim_start_matches('@');
	let is_login = |c: char| c.is_ascii_alphanumeric() || c == '_';
	if login.is_empty() || login.len() > 25 || !login.chars().all(is_login) {
		return Err(Failure::Told(render::unknown_streamer()));
	}
	let streamer = twitch.streamer(&login.to_lowercase()).await.map_err(failure)?;
	Ok(Some(streamer.ok_or_else(|| Failure::Told(render::unknown_streamer()))?))
}

fn failure(error: TwitchError) -> Failure {
	tracing::warn!(%error, "a request to Twitch failed");
	Failure::Told(render::no_answer())
}
