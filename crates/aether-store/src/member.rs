use std::collections::{HashMap, hash_map::Entry};

use compact_str::CompactString;
use serde::{Deserialize, Serialize};
use twilight_model::{
	gateway::payload::incoming::MemberUpdate,
	guild::Member as ModelMember,
	id::{
		Id,
		marker::{RoleMarker, UserMarker},
	},
	util::Timestamp,
};

/// What the member logs compare. Everything else about a member comes from the
/// event or the interaction that needs it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Member {
	pub roles: Box<[Id<RoleMarker>]>,
	pub nick: Option<Box<str>>,
	/// Unix seconds.
	pub joined_at: Option<u32>,
	/// Unix seconds. May be in the past: Discord does not clear it.
	pub timeout_until: Option<u32>,
}

impl From<&ModelMember> for Member {
	fn from(member: &ModelMember) -> Self {
		Self::new(&member.roles, member.nick.as_deref(), member.joined_at, member.communication_disabled_until)
	}
}

impl From<&MemberUpdate> for Member {
	fn from(member: &MemberUpdate) -> Self {
		Self::new(&member.roles, member.nick.as_deref(), member.joined_at, member.communication_disabled_until)
	}
}

impl Member {
	fn new(
		roles: &[Id<RoleMarker>],
		nick: Option<&str>,
		joined_at: Option<Timestamp>,
		timeout_until: Option<Timestamp>,
	) -> Self {
		let seconds = |timestamp: Timestamp| timestamp.as_secs().try_into().ok();
		Self {
			roles: roles.into(),
			nick: nick.map(Into::into),
			joined_at: joined_at.and_then(seconds),
			timeout_until: timeout_until.and_then(seconds),
		}
	}

	pub(crate) fn remove_role(&mut self, id: Id<RoleMarker>) {
		if self.roles.contains(&id) {
			self.roles = self.roles.iter().copied().filter(|role| *role != id).collect();
		}
	}
}

#[derive(Debug)]
struct Tracked {
	member: Member,
	/// The last member request that confirmed this member is in the guild.
	generation: u8,
}

/// The members of a guild whose settings need them.
#[derive(Debug, Default)]
pub struct Members {
	entries: HashMap<Id<UserMarker>, Tracked>,
	/// Only filled when the guild logs username changes. Discord sends
	/// `GUILD_MEMBER_UPDATE` to every guild a user shares with the bot, so each
	/// guild compares its own copy and no global user map is needed.
	usernames: Option<HashMap<Id<UserMarker>, CompactString>>,
	generation: u8,
	chunks_received: u32,
	complete: bool,
}

impl Members {
	pub(crate) fn new(usernames: bool) -> Self {
		Self { usernames: usernames.then(HashMap::new), ..Self::default() }
	}

	pub fn get(&self, id: Id<UserMarker>) -> Option<&Member> {
		self.entries.get(&id).map(|entry| &entry.member)
	}

	pub fn username(&self, id: Id<UserMarker>) -> Option<&str> {
		self.usernames.as_ref()?.get(&id).map(CompactString::as_str)
	}

	pub fn iter(&self) -> impl Iterator<Item = (Id<UserMarker>, &Member)> {
		self.entries.iter().map(|(id, entry)| (*id, &entry.member))
	}

	pub fn len(&self) -> usize {
		self.entries.len()
	}

	pub fn is_empty(&self) -> bool {
		self.entries.is_empty()
	}

	/// Whether every member has been received since the guild last connected.
	pub fn is_complete(&self) -> bool {
		self.complete
	}

	pub(crate) fn tracks_usernames(&self) -> bool {
		self.usernames.is_some()
	}

	/// Members may have joined or left while the shard was disconnected, so the
	/// list has to be requested again. The known members stay until then.
	pub(crate) fn mark_incomplete(&mut self) {
		self.complete = false;
	}

	pub(crate) fn upsert(
		&mut self,
		id: Id<UserMarker>,
		username: &str,
		member: Member,
	) -> (Option<Member>, Option<CompactString>) {
		let previous = match self.entries.entry(id) {
			Entry::Occupied(mut entry) => {
				let entry = entry.get_mut();
				entry.generation = self.generation;
				Some(std::mem::replace(&mut entry.member, member))
			}
			Entry::Vacant(entry) => {
				entry.insert(Tracked { member, generation: self.generation });
				None
			}
		};
		let previous_username = self.usernames.as_mut().and_then(|usernames| usernames.insert(id, username.into()));
		(previous, previous_username)
	}

	pub(crate) fn remove(&mut self, id: Id<UserMarker>) -> Option<Member> {
		if let Some(usernames) = &mut self.usernames {
			usernames.remove(&id);
		}
		self.entries.remove(&id).map(|entry| entry.member)
	}

	/// Discord sends no member updates when a role is deleted. Without this the
	/// next update of each member would log the role as removed.
	pub(crate) fn remove_role(&mut self, id: Id<RoleMarker>) {
		for entry in self.entries.values_mut() {
			entry.member.remove_role(id);
		}
	}

	pub(crate) fn apply_chunk(&mut self, index: u32, count: u32, members: &[ModelMember]) {
		if index == 0 {
			self.generation = self.generation.wrapping_add(1);
			self.chunks_received = 0;
		}
		for member in members {
			self.upsert(member.user.id, &member.user.name, member.into());
		}

		self.chunks_received += 1;
		if index + 1 == count && self.chunks_received == count {
			let generation = self.generation;
			self.entries.retain(|_, entry| entry.generation == generation);
			if let Some(usernames) = &mut self.usernames {
				usernames.retain(|id, _| self.entries.contains_key(id));
			}
			self.complete = true;
		}
	}
}
