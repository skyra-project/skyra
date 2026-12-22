use std::{
	collections::{HashMap, HashSet},
	sync::Arc,
	time::Duration,
};

use aether_db::{GuildSettings, SettingsStore};
use aether_store::{Guild, Retention, Store};
use parking_lot::Mutex;
use tokio::task::JoinSet;
use twilight_gateway::{Event, EventTypeFlags, MessageSender};
use twilight_http::Client;
use twilight_model::{
	gateway::payload::{incoming::GuildCreate, outgoing::RequestGuildMembers},
	id::{Id, marker::GuildMarker},
};

/// The events that anything reads. The others are not even parsed.
pub const EVENTS: EventTypeFlags = EventTypeFlags::READY
	.union(EventTypeFlags::RESUMED)
	.union(EventTypeFlags::GUILD_CREATE)
	.union(EventTypeFlags::GUILD_UPDATE)
	.union(EventTypeFlags::GUILD_DELETE)
	.union(EventTypeFlags::GUILD_EMOJIS_UPDATE)
	.union(EventTypeFlags::ROLE_CREATE)
	.union(EventTypeFlags::ROLE_UPDATE)
	.union(EventTypeFlags::ROLE_DELETE)
	.union(EventTypeFlags::CHANNEL_CREATE)
	.union(EventTypeFlags::CHANNEL_UPDATE)
	.union(EventTypeFlags::CHANNEL_DELETE)
	.union(EventTypeFlags::THREAD_CREATE)
	.union(EventTypeFlags::THREAD_UPDATE)
	.union(EventTypeFlags::THREAD_DELETE)
	.union(EventTypeFlags::THREAD_LIST_SYNC)
	.union(EventTypeFlags::MEMBER_ADD)
	.union(EventTypeFlags::MEMBER_UPDATE)
	.union(EventTypeFlags::MEMBER_REMOVE)
	.union(EventTypeFlags::MEMBER_CHUNK)
	.union(EventTypeFlags::VOICE_STATE_UPDATE)
	.union(EventTypeFlags::MESSAGE_CREATE)
	.union(EventTypeFlags::MESSAGE_UPDATE)
	.union(EventTypeFlags::MESSAGE_DELETE)
	.union(EventTypeFlags::MESSAGE_DELETE_BULK);

/// What every feature shares.
pub struct Bot {
	pub http: Client,
	pub settings: SettingsStore,
	pub store: Store,
	/// The guilds whose settings could not be loaded.
	failed: Mutex<HashMap<Id<GuildMarker>, MessageSender>>,
	/// The guilds whose members are being requested.
	requesting: Mutex<HashSet<Id<GuildMarker>>>,
}

impl Bot {
	pub fn new(http: Client, settings: SettingsStore, store: Store) -> Self {
		Self { http, settings, store, failed: Mutex::default(), requesting: Mutex::default() }
	}

	/// Handles an event on the shard's task, so it must not wait for anything.
	pub fn handle(self: &Arc<Self>, event: &Event, shard: &MessageSender) {
		self.store.apply(event);
		match event {
			Event::GuildCreate(event) => {
				if let GuildCreate::Available(guild) = &**event {
					self.prepare(guild.id, shard.clone());
				}
			}
			Event::GuildDelete(event) if event.unavailable != Some(true) => self.settings.evict(event.id),
			_ => {}
		}
	}

	/// Loads a guild's settings, and requests its members if they need them.
	pub fn prepare(self: &Arc<Self>, guild: Id<GuildMarker>, shard: MessageSender) {
		let bot = Arc::clone(self);
		tokio::spawn(async move {
			if let Err(error) = bot.load(guild, &shard).await {
				bot.retry(guild, shard, &error);
			}
		});
	}

	async fn load(self: &Arc<Self>, guild: Id<GuildMarker>, shard: &MessageSender) -> aether_db::Result<()> {
		if self.store.read(guild, |_| ()).is_none() {
			return Ok(());
		}
		let settings = self.settings.get(guild).await;
		// Without settings, nothing may be kept.
		self.store.set_retention(guild, settings.as_deref().map(retention).unwrap_or_default());
		settings?;
		self.request_members(guild, shard.clone());
		Ok(())
	}

	/// Loads the settings again later, in one task for all guilds.
	fn retry(self: &Arc<Self>, guild: Id<GuildMarker>, shard: MessageSender, error: &aether_db::Error) {
		let mut failed = self.failed.lock();
		let is_running = !failed.is_empty();
		failed.insert(guild, shard);
		if is_running {
			return;
		}
		tracing::error!(%error, "could not load the settings of a guild");
		let bot = Arc::clone(self);
		tokio::spawn(async move {
			loop {
				tokio::time::sleep(Duration::from_secs(30)).await;
				let guilds = bot.failed.lock().clone();
				let loads = guilds.into_iter().map(|(guild, shard)| {
					let bot = Arc::clone(&bot);
					async move { (guild, bot.load(guild, &shard).await) }
				});
				let results = loads.collect::<JoinSet<_>>().join_all().await;
				if let Some(error) = results.iter().find_map(|(_, result)| result.as_ref().err()) {
					let guilds = results.iter().filter(|(_, result)| result.is_err()).count();
					tracing::error!(guilds, %error, "could not load settings again");
				}

				let mut failed = bot.failed.lock();
				for (guild, _) in results.iter().filter(|(_, result)| result.is_ok()) {
					failed.remove(guild);
				}
				// Whoever adds one after this starts a new task.
				if failed.is_empty() {
					return;
				}
			}
		});
	}

	/// Requests a guild's members until they are complete, if its settings need
	/// them.
	fn request_members(self: &Arc<Self>, guild: Id<GuildMarker>, shard: MessageSender) {
		if !self.needs_members(guild) || !self.requesting.lock().insert(guild) {
			return;
		}
		let bot = Arc::clone(self);
		tokio::spawn(async move {
			loop {
				// Discord refuses to send the members of a guild twice in 30 seconds, and
				// a request is lost when the shard disconnects.
				let is_closed = shard.command(&RequestGuildMembers::builder(guild).query("", None)).is_err();
				if !is_closed {
					tokio::time::sleep(Duration::from_secs(120)).await;
				}
				let mut requesting = bot.requesting.lock();
				if is_closed || !bot.needs_members(guild) {
					requesting.remove(&guild);
					return;
				}
			}
		});
	}

	fn needs_members(&self, guild: Id<GuildMarker>) -> bool {
		self.store.read(guild, Guild::needs_members) == Some(true)
	}
}

/// The personal data that the guild's settings need.
fn retention(settings: &GuildSettings) -> Retention {
	Retention {
		members: settings.channels_logs_member_nickname_update.is_some()
			|| settings.channels_logs_member_roles_update.is_some()
			|| settings.channels_logs_member_remove.is_some()
			|| settings.events_timeout,
		usernames: settings.channels_logs_member_username_update.is_some(),
		messages: settings.channels_logs_message_delete.is_some()
			|| settings.channels_logs_message_delete_nsfw.is_some()
			|| settings.channels_logs_message_update.is_some()
			|| settings.channels_logs_message_update_nsfw.is_some()
			|| settings.channels_logs_prune.is_some(),
		voice_states: settings.channels_logs_voice_channel.is_some(),
	}
}
