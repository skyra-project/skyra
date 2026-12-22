use std::{sync::Arc, time::Duration};

use aether_db::{GuildSettings, SettingsStore};
use aether_store::{Guild, Retention, Store};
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
}

impl Bot {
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
			let settings = loop {
				match bot.settings.get(guild).await {
					Ok(settings) => break settings,
					Err(error) => tracing::error!(%guild, %error, "could not load the settings"),
				}
				// Without settings, nothing may be kept.
				bot.store.set_retention(guild, Retention::default());
				tokio::time::sleep(Duration::from_secs(30)).await;
				if bot.store.read(guild, |_| ()).is_none() {
					return;
				}
			};
			bot.store.set_retention(guild, retention(&settings));
			// Discord refuses to send the members of a guild twice in 30 seconds, and
			// a request is lost when the shard disconnects.
			while bot.store.read(guild, Guild::needs_members) == Some(true) {
				if shard.command(&RequestGuildMembers::builder(guild).query("", None)).is_err() {
					return;
				}
				tokio::time::sleep(Duration::from_secs(120)).await;
			}
		});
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
