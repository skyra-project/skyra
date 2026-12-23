use std::{
	collections::{HashMap, HashSet},
	sync::{Arc, OnceLock, Weak},
	time::Duration,
};

use aether_automod::Automod;
use aether_db::{Database, Deleted, GuildSettings, SettingsStore};
use aether_store::{Guild, Retention, Store};
use parking_lot::Mutex;
use reqwest::header::HeaderValue;
use time::OffsetDateTime;
use tokio::task::JoinSet;
use tokio_util::task::TaskTracker;
use twilight_gateway::{Event, EventTypeFlags, MessageSender};
use twilight_http::Client;
use twilight_model::{
	gateway::payload::{incoming::GuildCreate, outgoing::RequestGuildMembers},
	guild::Permissions,
	id::{
		Id,
		marker::{ChannelMarker, GuildMarker, RoleMarker, UserMarker},
	},
};

use crate::{
	automod::Invites,
	logs::Logs,
	moderation::{Locks, Targets, error_code},
	twitch::{Twitch, TwitchConfig},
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
	.union(EventTypeFlags::BAN_ADD)
	.union(EventTypeFlags::BAN_REMOVE)
	.union(EventTypeFlags::GUILD_AUDIT_LOG_ENTRY_CREATE)
	.union(EventTypeFlags::VOICE_STATE_UPDATE)
	.union(EventTypeFlags::MESSAGE_CREATE)
	.union(EventTypeFlags::MESSAGE_UPDATE)
	.union(EventTypeFlags::MESSAGE_DELETE)
	.union(EventTypeFlags::MESSAGE_DELETE_BULK)
	.union(EventTypeFlags::REACTION_ADD)
	.union(EventTypeFlags::REACTION_REMOVE)
	.union(EventTypeFlags::INTERACTION_CREATE);

/// What every feature shares.
pub struct Bot {
	pub started_at: OffsetDateTime,
	pub me: Id<UserMarker>,
	pub http: Client,
	/// For everything that is not Discord's API, and for the first answers to
	/// commands.
	pub web: reqwest::Client,
	/// Where to send those answers.
	pub answers: String,
	/// `None` when Skyra is not connected to it.
	pub twitch: Option<Twitch>,
	pub database: Database,
	pub settings: SettingsStore,
	pub store: Store,
	pub automod: Automod,
	pub invites: Invites,
	pub logs: Logs,
	pub targets: Targets,
	/// One lockdown changes at a time in each guild.
	pub lockdowns: Locks<Id<GuildMarker>>,
	/// The guilds whose members are being renamed.
	pub dehoisting: Mutex<HashSet<Id<GuildMarker>>>,
	/// The channels that have a notice about reaction roles right now.
	pub notices: Mutex<HashSet<Id<ChannelMarker>>>,
	/// What a stopping process waits for.
	pub tasks: TaskTracker,
	/// By shard number. Empty until the shards start.
	shards: OnceLock<Vec<MessageSender>>,
	/// The guilds that each connected shard still waits for.
	arriving: Mutex<HashMap<u32, HashSet<Id<GuildMarker>>>>,
	/// The guilds whose settings could not be loaded.
	failed: Mutex<HashSet<Id<GuildMarker>>>,
	/// The guilds whose members are being requested.
	requesting: Mutex<HashSet<Id<GuildMarker>>>,
}

impl Bot {
	pub fn new(
		me: Id<UserMarker>,
		http: Client,
		token: &str,
		database: Database,
		twitch: Option<TwitchConfig>,
		api_proxy: Option<&str>,
	) -> Arc<Self> {
		let api = api_proxy.map_or_else(|| "https://discord.com".to_owned(), |proxy| format!("http://{proxy}"));
		let web = reqwest::Client::builder().timeout(Duration::from_secs(30)).build().expect("TLS is set up");
		let token = format!("Bot {}", token.trim_start_matches("Bot "));
		let mut token = HeaderValue::from_str(&token).expect("Discord knows the token");
		token.set_sensitive(true);
		let twitch = twitch.map(|config| Twitch::new(config, web.clone()));
		Arc::new_cyclic(|bot: &Weak<Self>| {
			let bot = Weak::clone(bot);
			let settings = SettingsStore::new(database.clone(), move |guild, settings| {
				if let Some(bot) = bot.upgrade() {
					bot.store.set_retention(guild, retention(settings));
					bot.automod.settings_changed(guild, settings);
					bot.request_members(guild);
				}
			});
			Self {
				started_at: OffsetDateTime::now_utc(),
				me,
				http,
				invites: Invites::new(web.clone(), &api, token),
				web,
				answers: format!("{api}/api/v10/interactions"),
				twitch,
				database,
				settings,
				store: Store::new(me),
				automod: Automod::default(),
				logs: Logs::default(),
				targets: Targets::default(),
				lockdowns: Locks::default(),
				dehoisting: Mutex::default(),
				notices: Mutex::default(),
				tasks: TaskTracker::new(),
				shards: OnceLock::new(),
				arriving: Mutex::default(),
				failed: Mutex::default(),
				requesting: Mutex::default(),
			}
		})
	}

	/// Call this once, before the shards start.
	pub fn set_shards(&self, shards: Vec<MessageSender>) {
		self.shards.set(shards).expect("the shards start once");
	}

	/// Remembers which guilds a shard that connected will send. A resumed one
	/// only sends those that were still to arrive.
	pub fn connected(&self, shard: u32, event: &Event) {
		let mut arriving = self.arriving.lock();
		match event {
			Event::Ready(event) => {
				arriving.insert(shard, event.guilds.iter().map(|guild| guild.id).collect());
			}
			Event::Resumed => {
				arriving.entry(shard).or_default();
			}
			_ => {}
		}
	}

	/// Whether every shard has said which guilds it has.
	pub fn is_connected(&self) -> bool {
		self.shards.get().is_some_and(|shards| shards.len() == self.arriving.lock().len())
	}

	/// Whether what is known about a guild comes from Discord, and not from
	/// before a restart: its shard resumed, or received the guild again.
	pub fn is_current(&self, guild: Id<GuildMarker>) -> bool {
		let Some(shards) = self.shards.get() else { return false };
		let shard = shard_of(guild, shards.len());
		self.arriving.lock().get(&(shard as u32)).is_some_and(|guilds| !guilds.contains(&guild))
	}

	/// Whether Skyra is certainly not in a guild.
	pub fn is_missing(&self, guild: Id<GuildMarker>) -> bool {
		self.is_current(guild) && self.store.read(guild, |_| ()).is_none()
	}

	/// Whether Skyra has a permission, or may have it.
	pub fn has_permission(&self, guild: Id<GuildMarker>, permission: Permissions) -> bool {
		let has = self.store.read(guild, |guild| {
			guild.me.as_ref().is_none_or(|me| guild.permissions(self.me, &me.roles).contains(permission))
		});
		has.unwrap_or(true)
	}

	/// The roles of a member and whether they are timed out, or `None` when the
	/// user is not one.
	pub async fn member_roles(
		&self,
		guild: Id<GuildMarker>,
		user: Id<UserMarker>,
	) -> anyhow::Result<Option<(Vec<Id<RoleMarker>>, bool)>> {
		let is_timed_out =
			|until: Option<i64>| until.is_some_and(|until| until > OffsetDateTime::now_utc().unix_timestamp());
		let kept = self.store.read(guild, |guild| {
			// Those from before the guild connected again may have changed since.
			let member = guild.members.as_ref().filter(|members| members.is_complete())?.get(user)?;
			Some((member.roles.to_vec(), is_timed_out(member.timeout_until.map(i64::from))))
		});
		if let Some(member) = kept.flatten() {
			return Ok(Some(member));
		}
		match self.http.guild_member(guild, user).await {
			Ok(response) => {
				let member = response.model().await?;
				let until = member.communication_disabled_until.map(|until| until.as_secs());
				Ok(Some((member.roles, is_timed_out(until))))
			}
			Err(error) if matches!(error_code(&error), Some(10_004 | 10_007 | 10_013)) => Ok(None),
			Err(error) => Err(error.into()),
		}
	}

	/// Handles an event on the shard's task, so it must not wait for anything.
	pub fn handle(self: &Arc<Self>, event: &Event) {
		let before = self.store.apply(event);
		match event {
			Event::GuildCreate(event) => {
				if let GuildCreate::Available(guild) = &**event {
					if !self.arrived(guild.id) {
						self.guild_changed(guild.id, true);
					}
					self.prepare(guild.id);
				}
			}
			Event::GuildDelete(event) if event.unavailable != Some(true) => {
				self.arrived(event.id);
				self.settings.evict(event.id);
				self.automod.evict(event.id);
				self.guild_changed(event.id, false);
			}
			Event::ChannelDelete(event) => {
				if let Some(guild) = event.guild_id {
					self.automod.evict_channel(guild, event.id);
					self.end_deleted_lockdowns(guild, Deleted::Channel(event.id));
				}
			}
			Event::ThreadDelete(event) => {
				self.automod.evict_channel(event.guild_id, event.id);
				self.end_deleted_lockdowns(event.guild_id, Deleted::Channel(event.id));
			}
			Event::MessageCreate(event) => self.check_message(event, false),
			Event::MessageUpdate(event) => self.check_message(event, true),
			Event::ReactionAdd(event) => {
				self.check_reaction(event);
				self.react(event, true);
			}
			Event::ReactionRemove(event) => self.react(event, false),
			Event::RoleDelete(event) => {
				self.forget_role(event.guild_id, event.role_id);
				self.end_deleted_lockdowns(event.guild_id, Deleted::Role(event.role_id));
			}
			Event::InteractionCreate(event) => self.interact(event),
			Event::MemberAdd(event) => self.welcome(event),
			Event::GuildAuditLogEntryCreate(event) => {
				if let Some(guild) = event.guild_id {
					self.audit(guild, event);
				}
			}
			Event::BanAdd(event) => self.ban_changed(event.guild_id, event.user.id, false),
			Event::BanRemove(event) => self.ban_changed(event.guild_id, event.user.id, true),
			Event::MemberUpdate(event) => self.timeout_changed(event, &before),
			Event::VoiceStateUpdate(event) if event.channel_id.is_some() => {
				if let Some(guild) = event.guild_id {
					self.voice_changed(guild, event.user_id, event.mute);
				}
			}
			_ => {}
		}
		self.log(event, before);
	}

	/// Ends the lockdowns of a deleted channel or role, which leaves the channels
	/// of a category locked.
	fn end_deleted_lockdowns(self: &Arc<Self>, guild: Id<GuildMarker>, deleted: Deleted) {
		let bot = Arc::clone(self);
		self.tasks.spawn(async move {
			if let Err(error) = bot.database.hasten_lockdowns(guild, deleted).await {
				tracing::error!(%guild, %error, "could not end the lockdowns of a deleted channel or role");
			}
		});
	}

	/// Returns whether its shard was waiting for it. Otherwise, Skyra was just
	/// invited.
	fn arrived(&self, guild: Id<GuildMarker>) -> bool {
		self.arriving.lock().values_mut().any(|guilds| guilds.remove(&guild))
	}

	/// Remembers when Skyra was removed from a guild, for the cleanup.
	fn guild_changed(self: &Arc<Self>, guild: Id<GuildMarker>, is_joined: bool) {
		let bot = Arc::clone(self);
		self.tasks.spawn(async move {
			let result = if is_joined {
				bot.database.forget_removals(&[guild]).await
			} else {
				bot.database.record_removals(&[guild], OffsetDateTime::now_utc(), true).await
			};
			// The daily cleanup finds it as well.
			if let Err(error) = result {
				tracing::warn!(%guild, %error, "could not save whether Skyra is in a guild");
			}
		});
	}

	/// Loads a guild's settings, which decide what is kept about its members.
	pub fn prepare(self: &Arc<Self>, guild: Id<GuildMarker>) {
		let bot = Arc::clone(self);
		tokio::spawn(async move {
			if let Err(error) = bot.load(guild).await {
				bot.retry(guild, &error);
			}
		});
	}

	async fn load(&self, guild: Id<GuildMarker>) -> aether_db::Result<()> {
		if self.store.read(guild, |_| ()).is_none() {
			return Ok(());
		}
		let result = self.settings.refresh(guild).await;
		if result.is_err() {
			// Without settings, nothing may be kept.
			self.store.set_retention(guild, Retention::default());
		}
		result.map(drop)
	}

	/// Loads the settings again later, in one task for all guilds.
	fn retry(self: &Arc<Self>, guild: Id<GuildMarker>, error: &aether_db::Error) {
		let mut failed = self.failed.lock();
		let is_running = !failed.is_empty();
		failed.insert(guild);
		if is_running {
			return;
		}
		tracing::error!(%error, "could not load the settings of a guild");
		let bot = Arc::clone(self);
		tokio::spawn(async move {
			loop {
				tokio::time::sleep(Duration::from_secs(30)).await;
				let guilds = bot.failed.lock().clone();
				let loads = guilds.into_iter().map(|guild| {
					let bot = Arc::clone(&bot);
					async move { (guild, bot.load(guild).await) }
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
	fn request_members(self: &Arc<Self>, guild: Id<GuildMarker>) {
		if !self.needs_members(guild) || !self.requesting.lock().insert(guild) {
			return;
		}
		let bot = Arc::clone(self);
		tokio::spawn(async move {
			loop {
				{
					let mut requesting = bot.requesting.lock();
					if !bot.needs_members(guild) {
						requesting.remove(&guild);
						return;
					}
				}
				// Discord refuses to send the members of a guild twice in 30 seconds,
				// and a request is lost when the shard disconnects.
				if let Some(shards) = bot.shards.get() {
					let shard = &shards[shard_of(guild, shards.len())];
					_ = shard.command(&RequestGuildMembers::builder(guild).query("", None));
				}
				tokio::time::sleep(Duration::from_secs(120)).await;
			}
		});
	}

	fn needs_members(&self, guild: Id<GuildMarker>) -> bool {
		self.store.read(guild, Guild::needs_members) == Some(true)
	}
}

/// Which of the shards has a guild.
fn shard_of(guild: Id<GuildMarker>, shards: usize) -> usize {
	((guild.get() >> 22) % shards as u64) as usize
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
