use std::{
	collections::{HashMap, HashSet},
	sync::Arc,
	time::SystemTime,
};

use compact_str::CompactString;
use parking_lot::RwLock;
use twilight_model::{
	gateway::{event::Event, payload::incoming::GuildCreate},
	id::{
		Id,
		marker::{GuildMarker, MessageMarker, UserMarker},
	},
};

use crate::{Channel, Emoji, Guild, GuildMeta, Member, Message, Role, VoiceState};

/// Which personal data a guild's settings need. Turning one off drops what was
/// kept.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Retention {
	/// Nickname, role, timeout and leave logs.
	pub members: bool,
	/// The username log. Implies `members`.
	pub usernames: bool,
	/// Message delete, edit and prune logs, and `/snipe`.
	pub messages: bool,
}

/// What an event replaced. The new value is in the event.
#[derive(Clone, Debug, PartialEq)]
pub enum Before {
	/// The event replaced nothing, or nothing that was kept.
	Unknown,
	Channel(Channel),
	Emojis(Vec<Emoji>),
	Guild(Box<GuildMeta>),
	Member {
		member: Member,
		/// Only in guilds that log usernames.
		username: Option<CompactString>,
	},
	Message(Box<Message>),
	/// Only the messages that were kept, oldest first.
	Messages(Vec<(Id<MessageMarker>, Message)>),
	Role(Role),
	VoiceState(VoiceState),
}

#[derive(Debug)]
pub struct Store {
	me: Id<UserMarker>,
	guilds: RwLock<HashMap<Id<GuildMarker>, Arc<RwLock<Guild>>>>,
}

impl Store {
	pub fn new(me: Id<UserMarker>) -> Self {
		Self { me, guilds: RwLock::default() }
	}

	/// Reads a guild. The closure keeps the lock from being held across an
	/// await.
	pub fn read<T>(&self, id: Id<GuildMarker>, read: impl FnOnce(&Guild) -> T) -> Option<T> {
		let guild = self.guilds.read().get(&id).cloned()?;
		let guild = guild.read();
		Some(read(&guild))
	}

	fn write<T>(&self, id: Id<GuildMarker>, write: impl FnOnce(&mut Guild) -> T) -> Option<T> {
		let guild = self.guilds.read().get(&id).cloned()?;
		let mut guild = guild.write();
		Some(write(&mut guild))
	}

	pub fn guild_ids(&self) -> Vec<Id<GuildMarker>> {
		self.guilds.read().keys().copied().collect()
	}

	/// Adds a guild from a snapshot.
	pub fn restore(&self, guild: Guild) {
		self.guilds.write().insert(guild.id, Arc::new(RwLock::new(guild)));
	}

	/// Call this after a guild's first `GUILD_CREATE` and whenever its settings
	/// change. Its members may have to be requested after it, see
	/// [`Guild::needs_members`].
	pub fn set_retention(&self, id: Id<GuildMarker>, retention: Retention) {
		self.write(id, |guild| guild.set_retention(retention));
	}

	/// Forgets messages older than [`Messages::LIFETIME`](crate::Messages).
	pub fn sweep_messages(&self, now: SystemTime) {
		let guilds = self.guilds.read().values().cloned().collect::<Vec<_>>();
		for guild in guilds {
			if guild.read().messages.is_some()
				&& let Some(messages) = &mut guild.write().messages
			{
				messages.sweep(now);
			}
		}
	}

	/// Applies an event. Each guild belongs to one shard, so its events must be
	/// applied in the order the shard received them.
	pub fn apply(&self, event: &Event) -> Before {
		self.try_apply(event).unwrap_or(Before::Unknown)
	}

	fn try_apply(&self, event: &Event) -> Option<Before> {
		match event {
			// Skyra may have left guilds while the shard was disconnected.
			Event::Ready(event) => {
				let shard = event.shard?;
				let ids = event.guilds.iter().map(|guild| guild.id).collect::<HashSet<_>>();
				let is_of_shard =
					|id: &Id<GuildMarker>| (id.get() >> 22) % u64::from(shard.total()) == u64::from(shard.number());
				self.guilds.write().retain(|id, _| !is_of_shard(id) || ids.contains(id));
				None
			}
			Event::GuildCreate(event) => match &**event {
				GuildCreate::Available(guild) => {
					if self.write(guild.id, |current| current.reconnect(guild, self.me)).is_none() {
						let guild = Guild::new(guild, self.me);
						self.guilds.write().insert(guild.id, Arc::new(RwLock::new(guild)));
					}
					None
				}
				GuildCreate::Unavailable(guild) => self.set_unavailable(guild.id),
			},
			Event::GuildDelete(event) if event.unavailable == Some(true) => self.set_unavailable(event.id),
			Event::GuildDelete(event) => {
				let guild = self.guilds.write().remove(&event.id)?;
				Some(Before::Guild(Box::new(guild.read().meta.clone())))
			}
			Event::GuildUpdate(event) => self.write(event.id, |guild| {
				let next = GuildMeta::from_update(event, guild.meta.member_count);
				Before::Guild(Box::new(std::mem::replace(&mut guild.meta, next)))
			}),
			Event::GuildEmojisUpdate(event) => self.write(event.guild_id, |guild| {
				let next = event.emojis.iter().map(|emoji| (emoji.id, emoji.into())).collect();
				Before::Emojis(std::mem::replace(&mut guild.emojis, next).into_values().collect())
			}),

			Event::RoleCreate(event) => self.write(event.guild_id, |guild| guild.upsert_role(&event.role)),
			Event::RoleUpdate(event) => self.write(event.guild_id, |guild| guild.upsert_role(&event.role)),
			Event::RoleDelete(event) => self.write(event.guild_id, |guild| guild.delete_role(event.role_id)),

			Event::ChannelCreate(event) => self.write(event.guild_id?, |guild| guild.upsert_channel(event)),
			Event::ChannelUpdate(event) => self.write(event.guild_id?, |guild| guild.upsert_channel(event)),
			Event::ChannelDelete(event) => self.write(event.guild_id?, |guild| guild.delete_channel(event.id)),
			Event::ThreadCreate(event) => self.write(event.guild_id?, |guild| guild.upsert_channel(event)),
			Event::ThreadUpdate(event) => self.write(event.guild_id?, |guild| guild.upsert_channel(event)),
			Event::ThreadDelete(event) => self.write(event.guild_id, |guild| guild.delete_channel(event.id)),
			Event::ThreadListSync(event) => {
				self.write(event.guild_id, |guild| guild.sync_threads(event));
				None
			}

			Event::MemberAdd(event) => self.write(event.guild_id, |guild| {
				guild.meta.member_count += 1;
				let user = &event.member.user;
				guild.upsert_member(user.id == self.me, user.id, &user.name, (&event.member).into())
			}),
			Event::MemberUpdate(event) => self.write(event.guild_id, |guild| {
				guild.upsert_member(event.user.id == self.me, event.user.id, &event.user.name, (&**event).into())
			}),
			Event::MemberRemove(event) => self.write(event.guild_id, |guild| {
				guild.meta.member_count = guild.meta.member_count.saturating_sub(1);
				let member = guild.members.as_mut().and_then(|members| members.remove(event.user.id));
				member.map_or(Before::Unknown, |member| Before::Member { member, username: None })
			}),
			Event::MemberChunk(event) => {
				self.write(event.guild_id, |guild| {
					guild.apply_members(self.me, event.chunk_index, event.chunk_count, &event.members);
				});
				None
			}

			Event::VoiceStateUpdate(event) => self.write(event.guild_id?, |guild| {
				let previous = match VoiceState::from_model(event) {
					Some(state) => guild.voice_states.insert(event.user_id, state),
					None => guild.voice_states.remove(&event.user_id),
				};
				previous.map_or(Before::Unknown, Before::VoiceState)
			}),

			Event::MessageCreate(event) => {
				self.write(event.guild_id?, |guild| {
					if let Some(messages) = &mut guild.messages {
						messages.insert(event.id, (&event.message).into());
					}
				});
				None
			}
			Event::MessageUpdate(event) => self.write(event.guild_id?, |guild| {
				let previous = guild.messages.as_mut()?.edit(event.id, || (&event.0).into())?;
				Some(Before::Message(Box::new(previous)))
			})?,
			Event::MessageDelete(event) => self.write(event.guild_id?, |guild| {
				Some(Before::Message(Box::new(guild.messages.as_mut()?.remove(event.id)?)))
			})?,
			Event::MessageDeleteBulk(event) => self.write(event.guild_id?, |guild| {
				let messages = guild.messages.as_mut()?;
				let mut removed =
					event.ids.iter().filter_map(|id| Some((*id, messages.remove(*id)?))).collect::<Vec<_>>();
				removed.sort_unstable_by_key(|(id, _)| *id);
				Some(Before::Messages(removed))
			})?,
			_ => None,
		}
	}

	fn set_unavailable(&self, id: Id<GuildMarker>) -> Option<Before> {
		self.write(id, |guild| guild.available = false);
		None
	}
}
