use std::{cmp::Reverse, collections::HashMap};

use serde::{Deserialize, Serialize};
use twilight_model::{
	channel::Channel as ModelChannel,
	gateway::payload::incoming::ThreadListSync,
	guild::{Guild as ModelGuild, Member as ModelMember, Role as ModelRole},
	id::{
		Id,
		marker::{ChannelMarker, EmojiMarker, GuildMarker, RoleMarker, UserMarker},
	},
};

use crate::{
	Before, Channel, Emoji, GuildMeta, Member, Members, Messages, Origin, Retention, Role, VoiceStates,
	models::role_order,
};

#[derive(Debug, Deserialize, Serialize)]
pub struct Guild {
	pub id: Id<GuildMarker>,
	/// `false` during a Discord outage. The rest is what was last known.
	pub available: bool,
	pub meta: GuildMeta,
	pub channels: HashMap<Id<ChannelMarker>, Channel>,
	pub emojis: HashMap<Id<EmojiMarker>, Emoji>,
	pub roles: HashMap<Id<RoleMarker>, Role>,
	/// `None` when no feature of this guild needs them, which is only known once
	/// its settings are loaded. Left out of the snapshot, so the disk never has
	/// them.
	#[serde(skip)]
	pub voice_states: Option<VoiceStates>,
	#[serde(skip)]
	is_retention_known: bool,
	/// Skyra's own member, kept in every guild for permission checks.
	pub me: Option<Member>,
	/// `None` when no feature of this guild needs them.
	/// Left out of the snapshot, so the disk never has them.
	#[serde(skip)]
	pub members: Option<Members>,
	/// `None` when no feature of this guild needs them.
	/// Left out of the snapshot, so the disk never has them.
	#[serde(skip)]
	pub messages: Option<Messages>,
}

impl Guild {
	pub(crate) fn new(guild: &ModelGuild, me: Id<UserMarker>) -> Self {
		Self {
			id: guild.id,
			available: true,
			meta: GuildMeta::from_create(guild),
			channels: guild
				.channels
				.iter()
				.chain(guild.threads.iter().filter(|thread| !is_archived(thread)))
				.map(|channel| (channel.id, channel.into()))
				.collect(),
			emojis: guild.emojis.iter().map(|emoji| (emoji.id, emoji.into())).collect(),
			roles: guild.roles.iter().map(|role| (role.id, role.into())).collect(),
			voice_states: Some(VoiceStates::from_create(guild)),
			is_retention_known: false,
			me: guild.members.iter().find(|member| member.user.id == me).map(Into::into),
			members: None,
			messages: None,
		}
	}

	/// The guild connected again. Everything in `GUILD_CREATE` is replaced, and
	/// what it does not carry in full is kept.
	pub(crate) fn reconnect(&mut self, guild: &ModelGuild, me: Id<UserMarker>) {
		let mut next = Self::new(guild, me);
		next.me = next.me.or_else(|| self.me.take());
		next.members = self.members.take();
		next.messages = self.messages.take();
		next.voice_states = next.voice_states.filter(|_| self.voice_states.is_some() || !self.is_retention_known);
		next.is_retention_known = self.is_retention_known;
		if let Some(members) = &mut next.members {
			members.mark_incomplete();
		}
		*self = next;
	}

	pub fn retention(&self) -> Retention {
		Retention {
			members: self.members.is_some(),
			usernames: self.members.as_ref().is_some_and(Members::tracks_usernames),
			messages: self.messages.is_some(),
			voice_states: self.voice_states.is_some(),
		}
	}

	/// Whether the members have to be requested from Discord.
	pub fn needs_members(&self) -> bool {
		self.available && self.members.as_ref().is_some_and(|members| !members.is_complete())
	}

	pub(crate) fn set_retention(&mut self, retention: Retention) {
		self.is_retention_known = true;
		let current = self.retention();
		let members = retention.members || retention.usernames;
		if current.members != members || current.usernames != retention.usernames {
			self.members = members.then(|| Members::new(retention.usernames));
		}
		if current.messages != retention.messages {
			self.messages = retention.messages.then(Messages::default);
		}
		if current.voice_states != retention.voice_states {
			self.voice_states = retention.voice_states.then(VoiceStates::default);
		}
	}

	/// The channel whose permissions apply: a thread uses its parent's.
	pub fn permission_channel(&self, id: Id<ChannelMarker>) -> Option<&Channel> {
		let channel = self.channels.get(&id)?;
		if channel.kind.is_thread() { self.channels.get(&channel.parent_id?) } else { Some(channel) }
	}

	/// `None` when the channel is not kept, such as an archived thread.
	pub fn origin(&self, id: Id<ChannelMarker>) -> Option<Origin> {
		let nsfw = self.permission_channel(id)?.nsfw;
		Some(Origin { nsfw, parent_id: self.channels.get(&id)?.parent_id })
	}

	pub fn highest_role(&self, roles: &[Id<RoleMarker>]) -> Option<(Id<RoleMarker>, &Role)> {
		roles
			.iter()
			.filter_map(|id| self.roles.get_key_value(id))
			.map(|(id, role)| (*id, role))
			.max_by_key(|(id, role)| role_order(*id, role))
	}

	/// Sorts roles from the highest to the lowest.
	pub fn sort_roles(&self, roles: &mut [Id<RoleMarker>]) {
		roles.sort_by_key(|id| Reverse(self.roles.get(id).map(|role| role_order(*id, role))));
	}

	/// Whether a member with `roles` is above one with `others`.
	pub fn outranks(&self, roles: &[Id<RoleMarker>], others: &[Id<RoleMarker>]) -> bool {
		let highest = |roles| self.highest_role(roles).map(|(id, role)| role_order(id, role));
		highest(roles) > highest(others)
	}

	pub(crate) fn upsert_role(&mut self, role: &ModelRole) -> Before {
		self.roles.insert(role.id, role.into()).map_or(Before::Unknown, Before::Role)
	}

	pub(crate) fn delete_role(&mut self, id: Id<RoleMarker>) -> Before {
		if let Some(me) = &mut self.me {
			me.remove_role(id);
		}
		if let Some(members) = &mut self.members {
			members.remove_role(id);
		}
		self.roles.remove(&id).map_or(Before::Unknown, Before::Role)
	}

	pub(crate) fn upsert_channel(&mut self, channel: &ModelChannel) -> Before {
		let previous = if is_archived(channel) {
			self.channels.remove(&channel.id)
		} else {
			self.channels.insert(channel.id, channel.into())
		};
		previous.map_or(Before::Unknown, Before::Channel)
	}

	pub(crate) fn delete_channel(&mut self, id: Id<ChannelMarker>) -> Before {
		// Discord does not announce the threads that go with a channel. Children
		// of a category stay, and get their own update.
		self.channels.retain(|_, channel| !(channel.kind.is_thread() && channel.parent_id == Some(id)));
		self.channels.remove(&id).map_or(Before::Unknown, Before::Channel)
	}

	pub(crate) fn sync_threads(&mut self, sync: &ThreadListSync) {
		self.channels.retain(|_, channel| {
			let synced = sync.channel_ids.is_empty()
				|| channel.parent_id.is_some_and(|parent| sync.channel_ids.contains(&parent));
			!(channel.kind.is_thread() && synced)
		});
		for thread in &sync.threads {
			self.upsert_channel(thread);
		}
	}

	pub(crate) fn upsert_member(&mut self, is_me: bool, id: Id<UserMarker>, username: &str, member: Member) -> Before {
		if is_me {
			self.me = Some(member.clone());
		}
		let Some(members) = &mut self.members else { return Before::Unknown };
		match members.upsert(id, username, member) {
			(Some(member), username) => Before::Member { member, username },
			(None, _) => Before::Unknown,
		}
	}

	pub(crate) fn apply_members(&mut self, me: Id<UserMarker>, index: u32, count: u32, members: &[ModelMember]) {
		if let Some(member) = members.iter().find(|member| member.user.id == me) {
			self.me = Some(member.into());
		}
		if let Some(kept) = &mut self.members {
			kept.apply_chunk(index, count, members);
		}
	}
}

fn is_archived(channel: &ModelChannel) -> bool {
	channel.thread_metadata.as_ref().is_some_and(|metadata| metadata.archived)
}
