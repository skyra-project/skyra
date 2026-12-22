//! The logs of a guild, except the one of cases.
//!
//! What they need comes from the event and from what the store had before it.
//! Each log channel has a queue, so that many events become few messages.

use std::{
	collections::{HashMap, HashSet, VecDeque},
	sync::Arc,
	time::{Duration, Instant},
};

use aether_db::{CaseKind, GuildSettings, settings::List};
use aether_store::{Before, Channel, Emoji, Guild, GuildMeta, Message, Origin, Role};
use parking_lot::Mutex;
use time::OffsetDateTime;
use twilight_gateway::Event;
use twilight_http::request::channel::reaction::RequestReactionType;
use twilight_model::{
	channel::message::{Component, EmojiReactionType, MessageFlags},
	gateway::payload::incoming::{MemberRemove, MemberUpdate, MessageDeleteBulk, MessageUpdate, ReactionAdd},
	guild::{
		Permissions,
		audit_log::{AuditLogChange, AuditLogEntry, AuditLogEventType},
	},
	http::attachment::Attachment,
	id::{
		Id,
		marker::{ChannelMarker, GuildMarker, MessageMarker, RoleMarker, UserMarker},
	},
	voice::VoiceState,
};

use crate::{
	audit::created_at,
	bot::Bot,
	render::{
		self, Card, Media,
		logs::{self as cards, Person, Place},
	},
	settings::encode_emoji,
};

type ChannelId = Id<ChannelMarker>;
type GuildId = Id<GuildMarker>;
type MessageId = Id<MessageMarker>;
type UserId = Id<UserMarker>;

/// How long to wait for more events, and for the audit log to say who did it.
const COLLECT: Duration = Duration::from_secs(2);
/// How many events may wait for a channel.
const MAXIMUM_QUEUE: usize = 100;
/// How far apart an event and its audit log entry can be.
const NEAR: time::Duration = time::Duration::seconds(10);
/// How long to remember the audit log and the reactions.
const REMEMBER: Duration = Duration::from_mins(2);
/// The largest thumbnail to upload.
const MAXIMUM_IMAGE: u64 = 1024 * 1024;
/// How many pixels a thumbnail has at most on each side.
const THUMBNAIL: u64 = 300;

#[derive(Default)]
pub struct Logs {
	/// By log channel. A channel is here while a task posts in it.
	queues: Mutex<HashMap<ChannelId, Queue>>,
	/// Who did what a moment ago.
	audit: Mutex<VecDeque<Deed>>,
	/// How often each emoji was used on a message a moment ago.
	reactions: Mutex<HashMap<(MessageId, String), (usize, Instant)>>,
}

#[derive(Default)]
struct Queue {
	entries: Vec<Entry>,
	/// How many events did not fit.
	skipped: usize,
	/// When the last one arrived whose audit log entry may still come.
	asked_at: Option<Instant>,
}

struct Entry {
	card: Card,
	files: Vec<Attachment>,
	cause: Cause,
	at: OffsetDateTime,
}

/// How to find out who did it.
enum Cause {
	/// The event says it, or nobody can know.
	Known,
	Audit {
		kinds: &'static [AuditLogEventType],
		target: u64,
	},
	/// Someone is gone, who may have left or been removed.
	Gone {
		user: UserId,
		name: String,
		joined_at: Option<OffsetDateTime>,
		roles: Vec<Id<RoleMarker>>,
	},
}

/// An entry of the audit log, without what the logs do not need.
struct Deed {
	guild: GuildId,
	kind: AuditLogEventType,
	target: u64,
	by: UserId,
	/// Whether Skyra did it for them. There is another entry that names her.
	is_on_behalf: bool,
	at: OffsetDateTime,
	received_at: Instant,
}

impl Bot {
	/// Logs an event if the guild wants it. Called on the shard's task.
	pub fn log(self: &Arc<Self>, event: &Event, before: Before) {
		let Some(guild) = guild_of(event) else { return };
		if let Some(settings) = self.settings.cached(guild) {
			return self.log_with(guild, &settings, event, before);
		}
		if self.store.read(guild, |_| ()).is_none() {
			return;
		}
		// After a start, the events that she missed arrive before the settings.
		let (bot, event) = (Arc::clone(self), event.clone());
		self.tasks.spawn(async move {
			match bot.settings.get(guild).await {
				Ok(settings) => bot.log_with(guild, &settings, &event, before),
				// Loading them is tried again, which says it too.
				Err(error) => tracing::debug!(%guild, %error, "could not log an event"),
			}
		});
	}

	fn log_with(self: &Arc<Self>, guild: GuildId, settings: &GuildSettings, event: &Event, before: Before) {
		let scene = Scene { bot: self, guild, settings };
		match (event, before) {
			(Event::GuildAuditLogEntryCreate(entry), _) => self.remember(guild, entry),

			(Event::MemberAdd(event), _) => {
				let user = &event.member.user;
				let is_muted = settings.roles_muted.is_some_and(|muted| {
					settings.sticky_roles.iter().any(|sticky| sticky.user == user.id && sticky.roles.contains(&muted))
				});
				let person = Person { id: user.id, name: &user.name };
				scene.post(settings.channels_logs_member_add, Cause::Known, || {
					cards::joined(person, user.bot, created_at(user.id), is_muted)
				});
			}
			(Event::MemberRemove(event), before) => scene.gone(event, &before),
			(Event::MemberUpdate(event), Before::Member { member, username }) => {
				scene.member_changed(event, &member, username.as_deref());
			}
			(Event::VoiceStateUpdate(event), Before::VoiceState(before)) => {
				scene.voice_changed(event, before.map(|state| state.channel_id));
			}
			// She did not know who was connected when she began to look.
			(Event::VoiceStateUpdate(event), Before::Unknown) => scene.voice_changed(event, None),

			(Event::MessageCreate(event), _) => scene.images(event),
			(Event::MessageDelete(event), before) => {
				let message = if let Before::Message(message) = before { Some(*message) } else { None };
				scene.message_deleted(event.channel_id, event.id, message.as_ref());
			}
			(Event::MessageUpdate(event), before) => {
				let message = if let Before::Message(message) = before { Some(*message) } else { None };
				scene.message_edited(event, message.as_ref());
			}
			(Event::MessageDeleteBulk(event), before) => {
				let messages = if let Before::Messages(messages) = before { messages } else { vec![] };
				scene.messages_deleted(event, &messages);
			}
			(Event::ReactionAdd(event), _) => scene.reacted(event),

			(Event::RoleCreate(event), _) => {
				let cause = audit(&[AuditLogEventType::RoleCreate], event.role.id.get());
				scene.post(settings.channels_logs_role_create, cause, || {
					cards::role_created(event.role.id, &Role::from(&event.role))
				});
			}
			(Event::RoleUpdate(event), Before::Role(before)) => {
				let cause = audit(&[AuditLogEventType::RoleUpdate], event.role.id.get());
				scene.post(settings.channels_logs_role_update, cause, || {
					cards::role_changed(event.role.id, &before, &Role::from(&event.role))
				});
			}
			(Event::RoleDelete(event), Before::Role(before)) => {
				let cause = audit(&[AuditLogEventType::RoleDelete], event.role_id.get());
				scene.post(settings.channels_logs_role_delete, cause, || cards::role_deleted(event.role_id, &before));
			}

			(Event::ChannelCreate(event), _) => {
				let cause = audit(&[AuditLogEventType::ChannelCreate], event.id.get());
				scene.post(settings.channels_logs_channel_create, cause, || {
					cards::channel_created(guild, event.id, &Channel::from(&event.0))
				});
			}
			(Event::ChannelUpdate(event), Before::Channel(before)) => {
				let cause = audit(CHANNEL_CHANGES, event.id.get());
				scene.post(settings.channels_logs_channel_update, cause, || {
					cards::channel_changed(guild, event.id, &before, &Channel::from(&event.0))
				});
			}
			(Event::ChannelDelete(event), Before::Channel(before)) => {
				let cause = audit(&[AuditLogEventType::ChannelDelete], event.id.get());
				scene.post(settings.channels_logs_channel_delete, cause, || cards::channel_deleted(event.id, &before));
			}

			(Event::GuildEmojisUpdate(event), Before::Emojis(before)) => {
				let after = event.emojis.iter().map(Emoji::from).collect::<Vec<_>>();
				scene.emojis_changed(&before, &after);
			}
			(Event::GuildUpdate(event), Before::Guild(before)) => {
				let Some(after) = self.store.read(guild, |guild| guild.meta.clone()) else { return };
				let cause = audit(&[AuditLogEventType::GuildUpdate], event.id.get());
				scene.post(settings.channels_logs_server_update, cause, || {
					cards::server_changed(guild, &before as &GuildMeta, &after)
				});
			}
			_ => {}
		}
	}

	fn remember(&self, guild: GuildId, entry: &AuditLogEntry) {
		let is_read = match entry.action_type {
			AuditLogEventType::MemberUpdate => {
				entry.changes.iter().any(|change| matches!(change, AuditLogChange::Nick { .. }))
			}
			AuditLogEventType::MemberKick
			| AuditLogEventType::MemberBanAdd
			| AuditLogEventType::MemberRoleUpdate
			| AuditLogEventType::MessageBulkDelete
			| AuditLogEventType::RoleCreate
			| AuditLogEventType::RoleUpdate
			| AuditLogEventType::RoleDelete
			| AuditLogEventType::ChannelCreate
			| AuditLogEventType::ChannelDelete
			| AuditLogEventType::EmojiCreate
			| AuditLogEventType::EmojiUpdate
			| AuditLogEventType::EmojiDelete
			| AuditLogEventType::GuildUpdate => true,
			kind => CHANNEL_CHANGES.contains(&kind),
		};
		let (Some(target), Some(by), true) = (entry.target_id, entry.user_id, is_read) else { return };
		let mut deeds = self.logs.audit.lock();
		while deeds.front().is_some_and(|deed| deed.received_at.elapsed() > REMEMBER) {
			deeds.pop_front();
		}
		let (kind, at) = (entry.action_type, created_at(entry.id));
		let received_at = Instant::now();
		deeds.push_back(Deed { guild, kind, target: target.get(), by, is_on_behalf: false, at, received_at });
	}

	/// Says who is behind something that Skyra does next, which the audit log
	/// cannot know.
	pub fn on_behalf(&self, guild: GuildId, kind: AuditLogEventType, target: u64, by: UserId) {
		let (at, received_at) = (OffsetDateTime::now_utc(), Instant::now());
		self.logs.audit.lock().push_back(Deed { guild, kind, target, by, is_on_behalf: true, at, received_at });
	}

	/// Who did something about then, and what it was. If Skyra did it for
	/// someone, it is that person.
	fn who_did(
		&self,
		guild: GuildId,
		kinds: &[AuditLogEventType],
		target: u64,
		at: OffsetDateTime,
	) -> Option<(UserId, AuditLogEventType)> {
		let deeds = self.logs.audit.lock();
		let distance = |deed: &&Deed| (deed.at - at).abs();
		let is_it = |deed: &&Deed| {
			deed.guild == guild && deed.target == target && kinds.contains(&deed.kind) && distance(deed) < NEAR
		};
		let nearest = |is_on_behalf: bool| {
			deeds.iter().filter(is_it).filter(|deed| deed.is_on_behalf == is_on_behalf).min_by_key(distance)
		};
		let deed = nearest(false);
		let is_hers = deed.is_none_or(|deed| deed.by == self.me);
		let deed = if is_hers { nearest(true).or(deed) } else { deed };
		deed.map(|deed| (deed.by, deed.kind))
	}

	fn enqueue(self: &Arc<Self>, guild: GuildId, channel: ChannelId, entry: Entry) {
		let asked_at = (!matches!(entry.cause, Cause::Known)).then(Instant::now);
		let mut queues = self.logs.queues.lock();
		if let Some(queue) = queues.get_mut(&channel) {
			queue.asked_at = asked_at.or(queue.asked_at);
			if queue.entries.len() < MAXIMUM_QUEUE {
				queue.entries.push(entry);
			} else {
				queue.skipped += 1;
			}
			return;
		}
		queues.insert(channel, Queue { entries: vec![entry], skipped: 0, asked_at });
		drop(queues);

		let bot = Arc::clone(self);
		self.tasks.spawn(async move {
			loop {
				tokio::time::sleep(COLLECT).await;
				let queue = {
					let mut queues = bot.logs.queues.lock();
					let queue = queues.get_mut(&channel).map(std::mem::take).unwrap_or_default();
					if queue.entries.is_empty() {
						queues.remove(&channel);
						return;
					}
					queue
				};
				// The audit log needs the time for the last one as well.
				if let Some(asked_at) = queue.asked_at {
					tokio::time::sleep(COLLECT.saturating_sub(asked_at.elapsed())).await;
				}
				bot.post_logs(guild, channel, queue).await;
			}
		});
	}

	/// Posts events in as few messages as they fit in.
	async fn post_logs(&self, guild: GuildId, channel: ChannelId, queue: Queue) {
		let mut message = Vec::new();
		for entry in queue.entries {
			let files = entry.files.clone();
			let card = self.complete_card(guild, entry).await.build();
			if !files.is_empty() {
				// The names of the files are only unique in their own card.
				self.post_log(guild, channel, &std::mem::take(&mut message), &[]).await;
				self.post_log(guild, channel, &card, &files).await;
				continue;
			}
			let length = message.len();
			message.extend(card);
			if length > 0 && !render::fit(&message) {
				let rest = message.split_off(length);
				self.post_log(guild, channel, &std::mem::replace(&mut message, rest), &[]).await;
			}
		}
		self.post_log(guild, channel, &message, &[]).await;
		if queue.skipped > 0 {
			let mut card = cards::skipped(queue.skipped);
			card.footer = cards::footer(None, "", OffsetDateTime::now_utc());
			self.post_log(guild, channel, &card.build(), &[]).await;
		}
	}

	async fn post_log(&self, guild: GuildId, channel: ChannelId, components: &[Component], files: &[Attachment]) {
		if components.is_empty() {
			return;
		}
		let request = self.http.create_message(channel).flags(MessageFlags::IS_COMPONENTS_V2);
		if let Err(error) = request.components(components).attachments(files).await {
			self.forget_log_channel(guild, channel, &error).await;
		}
	}

	/// Adds who did it, if she knows.
	async fn complete_card(&self, guild: GuildId, entry: Entry) -> Card {
		let Entry { mut card, cause, at, .. } = entry;
		let by = match cause {
			Cause::Known => None,
			Cause::Audit { kinds, target } => self.who_did(guild, kinds, target, at).map(|(by, _)| by),
			Cause::Gone { user, name, joined_at, roles } => {
				// Her own cases know the moderator who asked her to do it.
				let case = self.recent_removal(guild, user).await.unwrap_or_else(|error| {
					tracing::warn!(%guild, %error, "could not look up why a member is gone");
					None
				});
				let removal = match case {
					Some(case) => case.kind.map(|kind| (case.moderator_id, kind)),
					None => {
						const KINDS: &[AuditLogEventType] =
							&[AuditLogEventType::MemberKick, AuditLogEventType::MemberBanAdd];
						self.who_did(guild, KINDS, user.get(), at).map(|(by, kind)| {
							(by, if kind == AuditLogEventType::MemberKick { CaseKind::Kick } else { CaseKind::Ban })
						})
					}
				};
				card = cards::left(Person { id: user, name: &name }, joined_at, &roles, removal.map(|(_, kind)| kind));
				removal.map(|(by, _)| by)
			}
		};
		card.footer = cards::footer(by, &card.footer, at);
		card
	}

	/// Whether nobody used the emoji on a message before the uses she saw.
	async fn is_first_reaction(&self, reaction: &ReactionAdd, key: &(MessageId, String)) -> bool {
		let emoji = match &reaction.emoji {
			EmojiReactionType::Custom { id, name, .. } => {
				RequestReactionType::Custom { id: *id, name: name.as_deref() }
			}
			EmojiReactionType::Unicode { name } => RequestReactionType::Unicode { name },
		};
		let users = async {
			let request = self.http.reactions(reaction.channel_id, reaction.message_id, &emoji).limit(100);
			anyhow::Ok(request.await?.models().await?.len())
		};
		match users.await {
			Ok(users) => users <= self.logs.reactions.lock().get(key).map_or(1, |(count, _)| *count),
			Err(error) => {
				tracing::debug!(channel = %reaction.channel_id, %error, "could not count reactions");
				false
			}
		}
	}

	/// A smaller version of an image, or of the first frame of a video.
	async fn thumbnail(&self, url: &str) -> anyhow::Result<Option<Vec<u8>>> {
		let mut response = self.web.get(url).send().await?.error_for_status()?;
		let mut image = Vec::new();
		while let Some(chunk) = response.chunk().await? {
			image.extend_from_slice(&chunk);
			if image.len() as u64 > MAXIMUM_IMAGE {
				return Ok(None);
			}
		}
		Ok(Some(image))
	}
}

const CHANNEL_CHANGES: &[AuditLogEventType] = &[
	AuditLogEventType::ChannelUpdate,
	AuditLogEventType::ChannelOverwriteCreate,
	AuditLogEventType::ChannelOverwriteUpdate,
	AuditLogEventType::ChannelOverwriteDelete,
];

fn audit(kinds: &'static [AuditLogEventType], target: u64) -> Cause {
	Cause::Audit { kinds, target }
}

/// Where something happened, and what the guild wants to know.
#[derive(Clone, Copy)]
struct Scene<'a> {
	bot: &'a Arc<Bot>,
	guild: GuildId,
	settings: &'a GuildSettings,
}

impl Scene<'_> {
	/// Posts a card, unless the log is off or there is nothing to say.
	fn post<C: Into<Option<Card>>>(self, log: Option<ChannelId>, cause: Cause, card: impl FnOnce() -> C) {
		if let Some(channel) = log
			&& let Some(mut card) = card().into()
		{
			let files = card.whole.take().and_then(|whole| self.attach(channel, &mut card, "message.txt", whole));
			let files = files.into_iter().collect();
			let entry = Entry { card, files, cause, at: OffsetDateTime::now_utc() };
			self.bot.enqueue(self.guild, channel, entry);
		}
	}

	/// The file with a text that is too long for its card, if Skyra may attach it.
	fn attach(self, log: ChannelId, card: &mut Card, name: &str, text: String) -> Option<Attachment> {
		if self.bot.can(self.guild, log, Permissions::ATTACH_FILES) {
			card.file = Some(name.to_owned());
			Some(Attachment::from_bytes(name.to_owned(), text.into_bytes(), 0))
		} else {
			card.facts.push(cards::NO_FILE.to_owned());
			None
		}
	}

	/// Where something may be logged that happened in a channel, or `None` for
	/// nowhere. That is also the answer when she does not know the channel, as it
	/// may be a thread of an ignored one. Its message may still know.
	fn origin(self, channel: ChannelId, message: Option<&Message>, lists: &[&List<ChannelId>]) -> Option<Origin> {
		let origin = self.read(|guild| {
			guild.origin(channel).or_else(|| {
				let origin = message?.origin?;
				// The rules of the parent may have changed since.
				let parent = origin.parent_id.and_then(|parent| guild.channels.get(&parent));
				Some(Origin { nsfw: origin.nsfw || parent.is_some_and(|parent| parent.nsfw), ..origin })
			})
		})?;
		let is_in = |list: &&List<ChannelId>| {
			list.contains(&channel) || origin.parent_id.is_some_and(|parent| list.contains(&parent))
		};
		(!lists.iter().any(is_in)).then_some(origin)
	}

	fn read<T>(self, read: impl FnOnce(&Guild) -> Option<T>) -> Option<T> {
		self.bot.store.read(self.guild, read).flatten()
	}

	fn gone(self, event: &MemberRemove, before: &Before) {
		let (joined_at, mut roles) = match before {
			Before::Member { member, .. } => (member.joined_at, member.roles.to_vec()),
			_ => (None, vec![]),
		};
		self.read(|guild| {
			guild.sort_roles(&mut roles);
			Some(())
		});
		let joined_at = joined_at.and_then(|at| OffsetDateTime::from_unix_timestamp(at.into()).ok());
		let person = Person { id: event.user.id, name: &event.user.name };
		let cause = Cause::Gone { user: event.user.id, name: event.user.name.clone(), joined_at, roles: roles.clone() };
		self.post(self.settings.channels_logs_member_remove, cause, || cards::left(person, joined_at, &roles, None));
	}

	fn member_changed(self, event: &MemberUpdate, before: &aether_store::Member, username: Option<&str>) {
		let person = Person { id: event.user.id, name: &event.user.name };
		if before.nick.as_deref() != event.nick.as_deref() {
			let cause = audit(&[AuditLogEventType::MemberUpdate], event.user.id.get());
			self.post(self.settings.channels_logs_member_nickname_update, cause, || {
				cards::renamed(person, false, before.nick.as_deref(), event.nick.as_deref())
			});
		}
		if let Some(username) = username.filter(|username| *username != event.user.name) {
			self.post(self.settings.channels_logs_member_username_update, Cause::Known, || {
				cards::renamed(person, true, Some(username), Some(&event.user.name))
			});
		}
		let only_in = |these: &[Id<RoleMarker>], others: &[Id<RoleMarker>]| {
			these.iter().copied().filter(|role| !others.contains(role)).collect::<Vec<_>>()
		};
		let (given, taken) = (only_in(&event.roles, &before.roles), only_in(&before.roles, &event.roles));
		if !given.is_empty() || !taken.is_empty() {
			let cause = audit(&[AuditLogEventType::MemberRoleUpdate], event.user.id.get());
			self.post(self.settings.channels_logs_member_roles_update, cause, || {
				cards::roles_changed(person, &given, &taken)
			});
		}
	}

	fn voice_changed(self, event: &VoiceState, before: Option<ChannelId>) {
		let after = event.channel_id;
		let is_bot = event.member.as_ref().is_some_and(|member| member.user.bot);
		if before == after || (is_bot && !self.settings.events_include_bots) {
			return;
		}
		let lists = [&self.settings.channels_ignore_voice_activity, &self.settings.channels_ignore_all];
		let is_ignored = |channel: ChannelId| {
			let parent = self.read(|guild| guild.channels.get(&channel)?.parent_id);
			let is_in = |list: &&List<ChannelId>| {
				list.contains(&channel) || parent.is_some_and(|parent| list.contains(&parent))
			};
			lists.iter().any(is_in)
		};
		if before.into_iter().chain(after).all(is_ignored) {
			return;
		}
		let name = event.member.as_ref().map_or("Unknown user", |member| &member.user.name);
		self.post(self.settings.channels_logs_voice_channel, Cause::Known, || {
			cards::voice(Person { id: event.user_id, name }, before, after)
		});
	}

	fn message_deleted(self, channel: ChannelId, id: MessageId, message: Option<&Message>) {
		let settings = self.settings;
		let is_wanted = match message {
			Some(message) => !message.author.bot || settings.events_include_bots,
			None => settings.events_unknown_messages,
		};
		let lists = [
			&settings.messages_ignore_channels,
			&settings.channels_ignore_message_delete,
			&settings.channels_ignore_all,
		];
		if !is_wanted {
			return;
		}
		let Some(origin) = self.origin(channel, message, &lists) else { return };
		let log = if origin.nsfw {
			settings.channels_logs_message_delete_nsfw
		} else {
			settings.channels_logs_message_delete
		};
		let place = Place { guild: self.guild, channel, message: id };
		self.post(log, Cause::Known, || cards::message_deleted(message, place));
	}

	fn message_edited(self, event: &MessageUpdate, before: Option<&Message>) {
		let settings = self.settings;
		// Discord also sends this when a link gets its preview.
		let is_edit = before.is_some()
			|| event
				.edited_timestamp
				.is_some_and(|at| (at.as_secs() - OffsetDateTime::now_utc().unix_timestamp()).abs() < 60);
		if !is_edit
			|| event.webhook_id.is_some()
			|| (event.author.bot && !settings.events_include_bots)
			|| (before.is_none() && !settings.events_unknown_messages)
		{
			return;
		}
		let lists =
			[&settings.messages_ignore_channels, &settings.channels_ignore_message_edit, &settings.channels_ignore_all];
		let Some(origin) = self.origin(event.channel_id, before, &lists) else { return };
		let log = if origin.nsfw {
			settings.channels_logs_message_update_nsfw
		} else {
			settings.channels_logs_message_update
		};
		let place = Place { guild: self.guild, channel: event.channel_id, message: event.id };
		let person = Person { id: event.author.id, name: &event.author.name };
		self.post(log, Cause::Known, || cards::message_edited(person, before, &Message::from(&event.0), place));
	}

	fn messages_deleted(self, event: &MessageDeleteBulk, kept: &[(MessageId, Message)]) {
		let settings = self.settings;
		let lists = [
			&settings.messages_ignore_channels,
			&settings.channels_ignore_message_delete,
			&settings.channels_ignore_all,
		];
		let Some(log) = settings.channels_logs_prune else { return };
		let Some(origin) = self.origin(event.channel_id, kept.first().map(|(_, message)| message), &lists) else {
			return;
		};
		let mut ids = event.ids.clone();
		ids.sort_unstable();
		let messages = ids.iter().map(|id| {
			let place = Place { guild: self.guild, channel: event.channel_id, message: *id };
			// Both are in order.
			let message = kept.binary_search_by_key(id, |(id, _)| *id).ok().map(|index| &kept[index].1);
			(place, message)
		});
		let name =
			self.read(|guild| guild.channels.get(&event.channel_id)?.name.as_ref().map(|name| format!("#{name}")));
		let name = name.unwrap_or_else(|| format!("the channel {}", event.channel_id));
		let text = cards::transcript(&name, &messages.collect::<Vec<_>>());

		let mut card = cards::messages_deleted(event.channel_id, ids.len());
		// What they said does not belong in a log that everyone may see.
		let (log, file) = match settings.channels_logs_message_delete_nsfw {
			Some(log) if origin.nsfw => (log, self.attach(log, &mut card, "messages.txt", text)),
			None if origin.nsfw => {
				card.facts.push(cards::AGE_RESTRICTED.to_owned());
				(log, None)
			}
			_ => (log, self.attach(log, &mut card, "messages.txt", text)),
		};
		let entry = Entry {
			files: file.into_iter().collect(),
			card,
			cause: audit(&[AuditLogEventType::MessageBulkDelete], event.channel_id.get()),
			at: OffsetDateTime::now_utc(),
		};
		self.bot.enqueue(self.guild, log, entry);
	}

	/// Keeps a small copy of each image, because the original goes away with its
	/// message.
	fn images(self, event: &twilight_model::channel::Message) {
		let Some(log) = self.settings.channels_logs_image else { return };
		if event.attachments.is_empty()
			|| event.author.bot
			|| event.webhook_id.is_some()
			|| self.origin(event.channel_id, None, &[&self.settings.channels_ignore_all]).is_none()
		{
			return;
		}
		let images = event.attachments.iter().filter_map(|attachment| {
			let kind = attachment.content_type.as_deref()?;
			let is_video = kind.starts_with("video/");
			if !is_video && !kind.starts_with("image/") {
				return None;
			}
			let (width, height) = fit_in(attachment.width?, attachment.height?);
			let mut url = reqwest::Url::parse(&attachment.proxy_url).ok()?;
			url.query_pairs_mut()
				.append_pair("format", "webp")
				.append_pair("width", &width.to_string())
				.append_pair("height", &height.to_string());
			Some((url.to_string(), attachment.filename.starts_with("SPOILER_")))
		});
		let images = images.collect::<Vec<_>>();
		if images.is_empty() {
			return;
		}
		let place = Place { guild: self.guild, channel: event.channel_id, message: event.id };
		let (author, name, guild) = (event.author.id, event.author.name.clone(), self.guild);
		let (bot, at) = (Arc::clone(self.bot), OffsetDateTime::now_utc());
		self.bot.tasks.spawn(async move {
			let (mut media, mut files) = (vec![], vec![]);
			for (index, (url, is_spoiler)) in (0..).zip(images) {
				match bot.thumbnail(&url).await {
					Ok(Some(image)) => {
						let name = format!("image-{index}.webp");
						media.push(Media { is_spoiler, ..Media::attached(&name) });
						files.push(Attachment::from_bytes(name, image, index));
					}
					Ok(None) => {}
					// The address has a signature, so it stays out of the message.
					Err(_) => tracing::debug!(%guild, "could not copy an image for the log"),
				}
			}
			if !files.is_empty() {
				let card = cards::images(Person { id: author, name: &name }, place, media);
				bot.enqueue(guild, log, Entry { card, files, cause: Cause::Known, at });
			}
		});
	}

	fn reacted(self, event: &ReactionAdd) {
		let settings = self.settings;
		let (Some(log), Some(member)) = (settings.channels_logs_reaction, &event.member) else { return };
		let (key, shown, image) = match &event.emoji {
			EmojiReactionType::Custom { animated, id, name } => {
				let name = name.as_deref().unwrap_or("emoji");
				let (letter, prefix) = if *animated { ('a', "a") } else { ('s', "") };
				let image = cards::emoji_image(id, *animated);
				(format!("{letter}{id}"), format!("<{prefix}:{name}:{id}> `:{name}:`"), Some(image))
			}
			EmojiReactionType::Unicode { .. } if !settings.events_twemoji_reactions => return,
			EmojiReactionType::Unicode { name } => (encode_emoji(name), name.clone(), None),
		};
		let lists =
			[&settings.messages_ignore_channels, &settings.channels_ignore_reaction_add, &settings.channels_ignore_all];
		if member.user.bot
			|| settings.selfmod_reactions_allowed.iter().any(|allowed| **allowed == *key)
			|| self.origin(event.channel_id, None, &lists).is_none()
		{
			return;
		}

		let key = (event.message_id, key);
		{
			let mut reactions = self.bot.logs.reactions.lock();
			if let Some((count, _)) = reactions.get_mut(&key).filter(|(_, at)| at.elapsed() < REMEMBER) {
				*count += 1;
				return;
			}
			reactions.insert(key.clone(), (1, Instant::now()));
		}
		let (bot, guild, event) = (Arc::clone(self.bot), self.guild, event.clone());
		let (name, at) = (member.user.name.clone(), OffsetDateTime::now_utc());
		self.bot.tasks.spawn(async move {
			if bot.is_first_reaction(&event, &key).await {
				let place = Place { guild, channel: event.channel_id, message: event.message_id };
				let card = cards::reaction(Person { id: event.user_id, name: &name }, place, &shown, image);
				bot.enqueue(guild, log, Entry { card, files: vec![], cause: Cause::Known, at });
			}
		});
	}

	fn emojis_changed(self, before: &[Emoji], after: &[Emoji]) {
		let settings = self.settings;
		for emoji in after {
			match before.iter().find(|old| old.id == emoji.id) {
				None => {
					let cause = audit(&[AuditLogEventType::EmojiCreate], emoji.id.get());
					self.post(settings.channels_logs_emoji_create, cause, || cards::emoji_created(emoji));
				}
				Some(old) if old != emoji => {
					let cause = audit(&[AuditLogEventType::EmojiUpdate], emoji.id.get());
					self.post(settings.channels_logs_emoji_update, cause, || cards::emoji_changed(old, emoji));
				}
				Some(_) => {}
			}
		}
		let kept = after.iter().map(|emoji| emoji.id).collect::<HashSet<_>>();
		for emoji in before.iter().filter(|emoji| !kept.contains(&emoji.id)) {
			let cause = audit(&[AuditLogEventType::EmojiDelete], emoji.id.get());
			self.post(settings.channels_logs_emoji_delete, cause, || cards::emoji_deleted(emoji));
		}
	}
}

impl Logs {
	/// Forgets what is too old to matter.
	pub fn sweep(&self) {
		self.reactions.lock().retain(|_, (_, at)| at.elapsed() < REMEMBER);
		self.audit.lock().retain(|deed| deed.received_at.elapsed() < REMEMBER);
	}
}

/// The size of a thumbnail with the same shape.
fn fit_in(width: u64, height: u64) -> (u64, u64) {
	let longest = width.max(height);
	if longest <= THUMBNAIL {
		return (width.max(1), height.max(1));
	}
	((width * THUMBNAIL / longest).max(1), (height * THUMBNAIL / longest).max(1))
}

fn guild_of(event: &Event) -> Option<GuildId> {
	match event {
		Event::GuildAuditLogEntryCreate(event) => event.guild_id,
		Event::MemberAdd(event) => Some(event.guild_id),
		Event::MemberRemove(event) => Some(event.guild_id),
		Event::MemberUpdate(event) => Some(event.guild_id),
		Event::VoiceStateUpdate(event) => event.guild_id,
		Event::MessageCreate(event) => event.guild_id,
		Event::MessageDelete(event) => event.guild_id,
		Event::MessageUpdate(event) => event.guild_id,
		Event::MessageDeleteBulk(event) => event.guild_id,
		Event::ReactionAdd(event) => event.guild_id,
		Event::RoleCreate(event) => Some(event.guild_id),
		Event::RoleUpdate(event) => Some(event.guild_id),
		Event::RoleDelete(event) => Some(event.guild_id),
		Event::ChannelCreate(event) => event.guild_id,
		Event::ChannelUpdate(event) => event.guild_id,
		Event::ChannelDelete(event) => event.guild_id,
		Event::GuildEmojisUpdate(event) => Some(event.guild_id),
		Event::GuildUpdate(event) => Some(event.id),
		_ => None,
	}
}
