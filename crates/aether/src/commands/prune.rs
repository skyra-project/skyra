//! Deletes many messages at once.

use std::cmp::Reverse;

use anyhow::Context;
use time::{Duration, OffsetDateTime};
use twilight_http::request::AuditLogReason;
use twilight_model::{
	application::command::Command,
	channel::{Attachment, Message},
	guild::{Permissions, audit_log::AuditLogEventType},
	id::{
		Id,
		marker::{MessageMarker, UserMarker},
	},
};
use twilight_util::builder::command::{BooleanBuilder, IntegerBuilder, StringBuilder, UserBuilder};

use super::{
	Answer, Failure, Invocation, Result, guild_command,
	options::{Options, read_message},
};
use crate::{
	audit::created_at,
	moderation::error_code,
	render::{
		commands::lacks,
		tools::{self as render, Pruned},
	},
};

/// Discord does not delete older messages together.
const MAXIMUM_AGE: Duration = Duration::days(14);
/// So that a message does not become too old meanwhile.
const MARGIN: Duration = Duration::minutes(1);
/// How many messages to get at once, and how often.
const PAGE: u16 = 100;
const PAGES: usize = 10;

const NEEDED: Permissions =
	Permissions::VIEW_CHANNEL.union(Permissions::READ_MESSAGE_HISTORY).union(Permissions::MANAGE_MESSAGES);

pub fn definition() -> Command {
	let filters = [
		("With attachments", "attachments"),
		("With images", "images"),
		("From bots", "bots"),
		("From people", "humans"),
		("With server invites", "invites"),
		("With links", "links"),
		("From Skyra", "skyra"),
	];
	guild_command("prune", "Delete recent messages from this channel.", Permissions::MANAGE_MESSAGES)
		.option(
			IntegerBuilder::new("amount", "How many messages to delete, from 1 to 100.")
				.min_value(1)
				.max_value(100)
				.required(true),
		)
		.option(UserBuilder::new("user", "Only delete messages from this user."))
		.option(StringBuilder::new("filter", "Only delete messages of this kind.").choices(filters))
		.option(StringBuilder::new("contains", "Only delete messages with this text.").max_length(100))
		.option(BooleanBuilder::new("include-pins", "Whether to delete pinned messages too. Defaults to no."))
		.option(
			StringBuilder::new("before", "Only delete messages before this one. Use its link or ID.").max_length(150),
		)
		.option(StringBuilder::new("after", "Only delete messages after this one. Use its link or ID.").max_length(150))
		.option(StringBuilder::new("age", "Only delete messages newer than this, for example 2h. At most 14 days."))
		.build()
}

pub async fn run(invocation: &mut Invocation, options: &Options) -> Result {
	let guild = invocation.guild()?;
	let channel = invocation.channel.context("a guild command has no channel")?;
	let amount = usize::try_from(options.integer("amount").context("a required option is missing")?)?;
	let (text, is_after) = match (options.string("before"), options.string("after")) {
		(Some(_), Some(_)) => return Err(Failure::Told(render::before_and_after())),
		(before, None) => (before, false),
		(None, after) => (after, true),
	};
	// The messages after the command are not part of it.
	let command = invocation.id.cast::<MessageMarker>();
	let mut from = command;
	if let Some(text) = text {
		let (other, message) = read_message(text).ok_or_else(|| Failure::Told(render::not_a_message()))?;
		// It would still be a position in this channel, and delete the wrong ones.
		if other.is_some_and(|other| other != channel) {
			return Err(Failure::Told(render::other_channel()));
		}
		from = message;
	}
	let age = options.duration("age", Duration::ZERO, MAXIMUM_AGE)?.unwrap_or(MAXIMUM_AGE);
	let oldest = OffsetDateTime::now_utc() - age.min(MAXIMUM_AGE - MARGIN);
	invocation.check_own_permissions(channel, NEEDED)?;
	invocation.defer(false).await?;

	let bot = invocation.bot.clone();
	let matches = matcher(options, bot.me)?;
	let refused = |error: twilight_http::Error| match error_code(&error) {
		Some(50_001 | 50_013) => Failure::Told(lacks(NEEDED, channel)),
		_ => error.into(),
	};
	let mut found = Vec::new();
	let mut end = None;
	if is_after {
		from = from.max(first_message(oldest)?);
	}
	'pages: for _ in 0..PAGES {
		let request = bot.http.channel_messages(channel);
		let request = if is_after { request.after(from) } else { request.before(from) };
		let mut messages = request.limit(PAGE).await.map_err(refused)?.model().await?;
		// The nearest first.
		if is_after {
			messages.sort_unstable_by_key(|message| message.id);
		} else {
			messages.sort_unstable_by_key(|message| Reverse(message.id));
		}
		for message in &messages {
			if created_at(message.id) < oldest || message.id > command {
				end = Some(Pruned::All);
				break 'pages;
			}
			if matches(message) {
				found.push(message.id);
			}
			if found.len() == amount {
				end = Some(Pruned::Enough);
				break 'pages;
			}
		}
		match messages.last() {
			Some(last) if messages.len() == usize::from(PAGE) => from = last.id,
			_ => {
				end = Some(Pruned::All);
				break;
			}
		}
	}

	let option = if is_after { "after" } else { "before" };
	let end = end.unwrap_or(Pruned::Checked(PAGES * usize::from(PAGE), option, from));
	let reason = render::reason("Pruned", &invocation.user);
	let result = match &*found {
		[] => Ok(()),
		[message] => bot.http.delete_message(channel, *message).reason(&reason).await.map(drop),
		messages => {
			bot.on_behalf(guild, AuditLogEventType::MessageBulkDelete, channel.get(), invocation.user.id);
			bot.http.delete_messages(channel, messages).reason(&reason).await.map(drop)
		}
	};
	match result {
		// Someone else deleted it first.
		Err(error) if error_code(&error) == Some(10_008) => {}
		result => result.map_err(refused)?,
	}
	invocation.answer(Answer::text(render::pruned(found.len(), end))).await
}

/// The text and the files. A forward has none of its own.
fn content(message: &Message) -> (&str, &[Attachment]) {
	match message.message_snapshots.first() {
		Some(snapshot) => (&snapshot.message.content, &snapshot.message.attachments),
		None => (&message.content, &message.attachments),
	}
}

fn is_image(attachment: &Attachment) -> bool {
	attachment.content_type.as_deref().is_some_and(|kind| kind.starts_with("image/"))
}

/// The position of the first message at a time.
fn first_message(time: OffsetDateTime) -> Result<Id<MessageMarker>> {
	let since = u64::try_from(time.unix_timestamp_nanos() / 1_000_000)? - 1_420_070_400_000;
	Ok(Id::new_checked(since << 22).context("Discord did not exist then")?)
}

fn matcher(options: &Options, me: Id<UserMarker>) -> Result<impl Fn(&Message) -> bool> {
	let user = options.user("user").map(|user| user.id);
	let text = options.string("contains").map(str::to_lowercase).filter(|text| !text.is_empty());
	let with_pins = options.boolean("include-pins").unwrap_or(false);
	let filter = options.string("filter");
	let author = (filter == Some("skyra")).then_some(me);
	let filter: fn(&Message) -> bool = match filter {
		None | Some("skyra") => |_| true,
		Some("attachments") => |message| !content(message).1.is_empty(),
		Some("images") => |message| content(message).1.iter().any(is_image),
		Some("bots") => |message| message.author.bot,
		Some("humans") => |message| !message.author.bot,
		Some("invites") => |message| aether_automod::has_invite(content(message).0),
		Some("links") => |message| aether_automod::has_link(content(message).0),
		Some(_) => return Err(anyhow::anyhow!("/prune has an unknown filter").into()),
	};
	Ok(move |message: &Message| {
		message.kind.deletable()
			&& (with_pins || !message.pinned)
			&& user.is_none_or(|user| message.author.id == user)
			&& author.is_none_or(|author| message.author.id == author)
			&& text.as_ref().is_none_or(|text| content(message).0.to_lowercase().contains(text))
			&& filter(message)
	})
}
