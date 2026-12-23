//! Locks channels, threads and the whole server, and unlocks them again.

use std::{future::Future, time::Duration as StdDuration};

use aether_db::{Lockdown, Locked, SavedLockdown};
use time::{Duration, OffsetDateTime};
use tokio::time::sleep;
use twilight_http::request::AuditLogReason;
use twilight_model::{
	channel::{Channel, ChannelType},
	guild::{Permissions, Role, audit_log::AuditLogEventType},
	http::permission_overwrite::{PermissionOverwrite, PermissionOverwriteType},
	id::{
		Id,
		marker::{ChannelMarker, GenericMarker, GuildMarker, RoleMarker, UserMarker},
	},
};

use crate::{
	bot::Bot,
	moderation::{error_code, is_refusal},
};

type GuildId = Id<GuildMarker>;
type ChannelId = Id<ChannelMarker>;
type RoleId = Id<RoleMarker>;
type UserId = Id<UserMarker>;

/// What a lockdown of the server takes from a role.
const SERVER: Permissions = Permissions::SEND_MESSAGES.union(Permissions::SEND_MESSAGES_IN_THREADS);
/// What a lockdown denies a role in a channel.
const CHAT: Permissions = SERVER.union(Permissions::CREATE_PUBLIC_THREADS).union(Permissions::CREATE_PRIVATE_THREADS);

/// How long to wait at most for a moderator to change what keeps a lockdown
/// from ending.
const LONGEST_WAIT: Duration = Duration::HOUR;

/// What to lock or unlock, and for whom. Threads are locked for everyone.
#[derive(Clone, Copy, Debug)]
pub struct Place {
	pub guild: GuildId,
	/// `None` for the whole server.
	pub channel: Option<ChannelId>,
	pub role: RoleId,
}

/// Who asked for it, and the reason in the audit log.
#[derive(Clone, Copy, Debug)]
pub struct Order<'a> {
	pub by: UserId,
	pub reason: &'a str,
}

/// What to do with a channel that is locked without Skyra knowing about it. It
/// may be read-only on purpose.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unknown {
	Ask,
	Unlock,
}

#[derive(Clone, Copy, Debug)]
pub struct Done {
	pub ends_at: Option<OffsetDateTime>,
	/// What the role keeps, because Skyra lacks it.
	pub kept: Permissions,
	pub is_category: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum LockdownError {
	#[error("it is already locked")]
	AlreadyLocked,
	#[error("it is not locked")]
	NotLocked,
	#[error("everyone can still talk, whatever the role has")]
	EveryoneCan,
	#[error("administrators cannot be locked out")]
	Administrator,
	#[error("Skyra lacks {0:?} in the channel")]
	Lacks(Permissions),
	#[error("Skyra cannot change the role")]
	RoleUnmanageable,
	/// She could not give them back.
	#[error("Skyra herself lacks {0:?}")]
	LacksOwn(Permissions),
	#[error("Skyra does not know about this lockdown")]
	Unknown,
	#[error("someone locked it while Skyra was asking")]
	Changed,
	#[error("the channel or role does not exist")]
	Gone,
	#[error("Discord does not let Skyra do it")]
	Forbidden,
	#[error("the server is not known yet")]
	NotReady,
	#[error("Discord does not say whether it happened")]
	Unclear(#[source] Box<Self>),
	#[error(transparent)]
	Database(#[from] aether_db::Error),
	#[error("Discord's answer could not be read")]
	Unreadable(#[from] twilight_http::response::DeserializeBodyError),
	#[error(transparent)]
	Discord(twilight_http::Error),
}

type Result<T = (), E = LockdownError> = std::result::Result<T, E>;

impl From<twilight_http::Error> for LockdownError {
	fn from(error: twilight_http::Error) -> Self {
		match error_code(&error) {
			Some(10_003 | 10_011) => Self::Gone,
			Some(50_001 | 50_013) => Self::Forbidden,
			_ => Self::Discord(error),
		}
	}
}

impl LockdownError {
	/// Whether Discord may have done it anyway.
	fn is_unclear(&self) -> bool {
		matches!(self, Self::Discord(error) if !is_refusal(error))
	}
}

/// Read from Discord, as an event about the last change may still be on its way.
enum Target {
	Role(Role),
	Channel(Box<Channel>),
}

/// The saved lockdowns of a server.
struct Saved {
	/// The latest one of the place.
	current: Option<SavedLockdown>,
	/// The rows of the place. There can only be more than one from the
	/// TypeScript bot.
	rows: Vec<i32>,
	others: Vec<SavedLockdown>,
}

/// What came of undoing a lockdown.
#[derive(Default)]
struct Undone {
	/// Whether anything was still locked.
	was_locked: bool,
	channels: Failures,
}

/// The channels of a category that are not as they should be once it is
/// unlocked, because of Discord.
#[derive(Default)]
pub struct Failures {
	/// They are still locked.
	pub locked: Vec<ChannelId>,
	/// They had a lockdown of their own, but they are open.
	pub opened: Vec<ChannelId>,
}

impl Failures {
	fn is_empty(&self) -> bool {
		self.locked.is_empty() && self.opened.is_empty()
	}
}

/// A channel that needs more than unlocking its category.
struct Child {
	channel: Channel,
	/// Whether the category's lockdown locked it too.
	is_inherited: bool,
	/// Whether Discord unlocks it along with the category.
	is_synced: bool,
}

/// Skyra in a channel.
struct Own {
	/// In the server.
	permissions: Permissions,
	/// In the channel.
	here: Permissions,
	roles: Vec<RoleId>,
}

impl Bot {
	pub async fn lock(&self, place: Place, order: Order<'_>, duration: Option<Duration>) -> Result<Done> {
		let _lock = self.lockdowns.lock(place.guild).await;
		let target = self.target(place).await?;
		let saved = self.saved(place).await?;
		let ends_at = duration.map(|duration| OffsetDateTime::now_utc() + duration);
		let (kept, is_category) = match &target {
			Target::Role(role) => {
				self.lock_server(place.guild, role, order, ends_at, &saved).await?;
				(Permissions::empty(), false)
			}
			Target::Channel(channel) if channel.kind.is_thread() => {
				self.lock_thread(place.guild, channel, order, ends_at, &saved).await?;
				(Permissions::empty(), false)
			}
			Target::Channel(channel) => {
				let kept = self.lock_channel(place, channel, order, ends_at, &saved).await?;
				(kept, channel.kind == ChannelType::GuildCategory)
			}
		};
		Ok(Done { ends_at, kept, is_category })
	}

	pub async fn unlock(&self, place: Place, order: Order<'_>, unknown: Unknown) -> Result<Failures> {
		let _lock = self.lockdowns.lock(place.guild).await;
		let target = self.target(place).await?;
		let mut saved = self.saved(place).await?;
		match &target {
			Target::Role(role) => self.check_editable(place.guild, role)?,
			Target::Channel(channel) => self.check_channel(place.guild, channel)?,
		}
		if saved.current.is_none()
			&& let Target::Channel(channel) = &target
			&& let Some((category, index)) = self.inherited(channel, place.role, &saved.others).await?
		{
			if unknown == Unknown::Unlock {
				return Err(LockdownError::Changed);
			}
			return self.unlock_inherited(place, channel, category.as_ref(), index, &mut saved.others, order).await;
		}
		let current = saved.current.map(|saved| saved.lockdown);
		let locked = match (&target, current.as_ref().map(|lockdown| lockdown.locked)) {
			(Target::Channel(channel), Some(_)) if !channel.kind.is_thread() && unknown == Unknown::Unlock => {
				return Err(LockdownError::Changed);
			}
			(_, Some(locked)) => locked,
			(Target::Role(_), None) => return Err(LockdownError::NotLocked),
			(Target::Channel(channel), None) if channel.kind.is_thread() => Locked::Thread { channel_id: channel.id },
			(Target::Channel(channel), None) => {
				if !overwrite(channel, place.role.cast()).1.contains(Permissions::SEND_MESSAGES) {
					return Err(LockdownError::NotLocked);
				}
				if unknown == Unknown::Ask {
					return Err(LockdownError::Unknown);
				}
				Locked::Channel {
					channel_id: channel.id,
					role_id: place.role,
					permissions_applied: Permissions::SEND_MESSAGES,
					permissions_original_allow: Permissions::empty(),
					permissions_original_deny: Permissions::empty(),
					granted_access: false,
				}
			}
		};
		self.credit(place, order.by);
		let lockdown = current.unwrap_or_else(|| Lockdown::new(place.guild, order.by, locked));
		let undone = self.undo(place.guild, &target, &lockdown, &mut saved.others, order.reason).await?;
		for row in saved.rows {
			self.database.delete_task(row).await?;
		}
		if undone.was_locked || !undone.channels.is_empty() {
			Ok(undone.channels)
		} else {
			Err(LockdownError::NotLocked)
		}
	}

	/// Unlocks a channel that the lockdown of its category locked, while the
	/// category stays locked.
	async fn unlock_inherited(
		&self,
		place: Place,
		channel: &Channel,
		category: Option<&Channel>,
		index: usize,
		others: &mut [SavedLockdown],
		order: Order<'_>,
	) -> Result<Failures> {
		self.credit(place, order.by);
		self.record_inherited(channel, category, others).await?;
		let locked = others[index].lockdown.locked;
		let was_locked = self.undo_channel(place.guild, channel, category, locked, others, order.reason).await?;
		// What it denies from now on is not part of the lockdown.
		let SavedLockdown { id, lockdown, .. } = &mut others[index];
		if let Some(synced) = &mut lockdown.synced_channel_ids
			&& synced.contains(&channel.id)
		{
			synced.retain(|id| *id != channel.id);
			self.database.update_lockdown(*id, lockdown).await?;
		}
		if was_locked { Ok(Failures::default()) } else { Err(LockdownError::NotLocked) }
	}

	/// Saves that the lockdowns of a channel's category lock the channel too,
	/// before a change to the channel ends the sync.
	async fn record_inherited(
		&self,
		channel: &Channel,
		category: Option<&Channel>,
		others: &mut [SavedLockdown],
	) -> Result<(), aether_db::Error> {
		for SavedLockdown { id, lockdown, .. } in others {
			let is_saved = lockdown.synced_channel_ids.as_ref().is_some_and(|synced| synced.contains(&channel.id));
			if !is_saved && is_inherited(channel, category, lockdown) {
				lockdown.synced_channel_ids.get_or_insert_default().push(channel.id);
				self.database.update_lockdown(*id, lockdown).await?;
			}
		}
		Ok(())
	}

	/// The lockdown of a category that locked this channel too, by its place in
	/// `others`, and the category that the channel is in.
	async fn inherited(
		&self,
		channel: &Channel,
		role: RoleId,
		others: &[SavedLockdown],
	) -> Result<Option<(Option<Channel>, usize)>> {
		let is_of = |saved: &SavedLockdown, id: Option<ChannelId>| {
			matches!(saved.lockdown.locked, Locked::Channel { channel_id, role_id, .. }
				if role_id == role && id.is_none_or(|id| id == channel_id))
		};
		if channel.kind.is_thread() || !others.iter().any(|saved| is_of(saved, None)) {
			return Ok(None);
		}
		let category = match channel.parent_id {
			Some(parent) if others.iter().any(|saved| is_of(saved, Some(parent))) => match self.channel(parent).await {
				Ok(category) => Some(category),
				Err(LockdownError::Gone | LockdownError::Forbidden) => None,
				Err(error) => return Err(error),
			},
			_ => None,
		};
		let index = others
			.iter()
			.position(|saved| is_of(saved, None) && is_inherited(channel, category.as_ref(), &saved.lockdown));
		Ok(index.map(|index| (category, index)))
	}

	/// Ends a lockdown whose time is over.
	pub async fn end_lockdown(&self, due: SavedLockdown, is_starting: bool, reason: &str) -> aether_db::Result<()> {
		let guild = due.lockdown.guild_id;
		let now = OffsetDateTime::now_utc();
		match self.store.read(guild, |guild| guild.available) {
			Some(true) => {}
			None if !is_starting => return self.database.postpone_task(due.id, now + LONGEST_WAIT).await,
			_ => return self.database.postpone_task(due.id, now + Duration::minutes(1)).await,
		}
		let place = match due.lockdown.locked {
			Locked::Guild { role_id: role, .. } => Place { guild, channel: None, role },
			Locked::Channel { channel_id, role_id: role, .. } => Place { guild, channel: Some(channel_id), role },
			Locked::Thread { channel_id } => Place { guild, channel: Some(channel_id), role: guild.cast() },
		};
		let _lock = self.lockdowns.lock(guild).await;
		// Before the lock, someone may have unlocked it or locked it again.
		let mut saved = self.saved(place).await?;
		if !saved.rows.contains(&due.id) {
			return Ok(());
		}
		let Some(current) = saved.current.filter(|current| current.id == due.id) else {
			return self.database.delete_task(due.id).await;
		};
		let undone = async {
			match self.target(place).await {
				Ok(target) => self.undo(guild, &target, &current.lockdown, &mut saved.others, reason).await,
				// Discord keeps the channels of a deleted category, and what it denied them.
				Err(LockdownError::Gone) if current.lockdown.synced_channel_ids.is_some() => {
					self.undo_category(guild, None, &current.lockdown, &mut saved.others, reason).await
				}
				Err(error) => Err(error),
			}
		};
		match undone.await {
			Ok(Undone { channels: Failures { locked, opened }, .. }) => {
				if !locked.is_empty() {
					tracing::warn!(%guild, channels = ?locked, "could not unlock some channels of a category");
				}
				if !opened.is_empty() {
					tracing::warn!(%guild, channels = ?opened, "could not leave some channels of a category locked");
				}
				self.database.delete_task(due.id).await
			}
			Err(LockdownError::Gone) => self.database.delete_task(due.id).await,
			Err(LockdownError::Database(error)) => Err(error),
			Err(error) => {
				tracing::warn!(%guild, row = due.id, %error, "could not end a lockdown");
				if error.is_unclear() {
					return self.database.postpone_task(due.id, now + Duration::minutes(1)).await;
				}
				let wait = Duration::seconds(30) * 2_i32.pow(due.retries.min(7));
				self.database.retry_lockdown(due.id, now + wait.min(LONGEST_WAIT)).await
			}
		}
	}

	async fn channel(&self, channel: ChannelId) -> Result<Channel> {
		Ok(self.http.channel(channel).await?.model().await?)
	}

	async fn target(&self, place: Place) -> Result<Target> {
		if let Some(channel) = place.channel {
			return Ok(Target::Channel(Box::new(self.channel(channel).await?)));
		}
		let roles = self.http.roles(place.guild).await?.model().await?;
		roles.into_iter().find(|role| role.id == place.role).map(Target::Role).ok_or(LockdownError::Gone)
	}

	async fn saved(&self, place: Place) -> Result<Saved, aether_db::Error> {
		let (mut here, others) =
			self.database.lockdowns(place.guild).await?.into_iter().partition::<Vec<_>, _>(|saved| {
				match saved.lockdown.locked {
					Locked::Guild { role_id, .. } => place.channel.is_none() && role_id == place.role,
					Locked::Channel { channel_id, role_id, .. } => {
						place.channel == Some(channel_id) && role_id == place.role
					}
					Locked::Thread { channel_id } => place.channel == Some(channel_id),
				}
			});
		let rows = here.iter().map(|saved| saved.id).collect();
		Ok(Saved { current: here.pop(), rows, others })
	}

	fn own(&self, guild: GuildId, channel: Option<&Channel>) -> Result<Own> {
		let own = self.store.read(guild, |guild| {
			let roles = &guild.me.as_ref()?.roles;
			let permissions = guild.permissions(self.me, roles);
			let here = match channel {
				None => permissions,
				// Its parent has the permissions.
				Some(thread) if thread.kind.is_thread() => guild.permissions_in(self.me, roles, thread.parent_id?)?,
				Some(channel) => guild.permissions_with(self.me, roles, overwrites(channel)),
			};
			Some(Own { permissions, here, roles: roles.to_vec() })
		});
		own.flatten().ok_or(LockdownError::NotReady)
	}

	fn check_editable(&self, guild: GuildId, role: &Role) -> Result {
		let own = self.own(guild, None)?;
		let is_below = self.store.read(guild, |guild| guild.outranks(&own.roles, &[role.id]));
		let can = own.permissions.contains(Permissions::MANAGE_ROLES) && is_below == Some(true);
		if can && !role.managed { Ok(()) } else { Err(LockdownError::RoleUnmanageable) }
	}

	fn check_channel(&self, guild: GuildId, channel: &Channel) -> Result {
		let mut needed = Permissions::VIEW_CHANNEL;
		needed |= if channel.kind.is_thread() {
			Permissions::MANAGE_THREADS
		} else {
			Permissions::MANAGE_CHANNELS | Permissions::MANAGE_ROLES
		};
		if is_voice(channel) {
			// Discord wants it to manage a voice channel.
			needed |= Permissions::CONNECT;
		}
		match needed - self.own(guild, Some(channel))?.here {
			missing if missing.is_empty() => Ok(()),
			missing => Err(LockdownError::Lacks(missing)),
		}
	}

	/// The logs name who asked for it.
	fn credit(&self, place: Place, by: UserId) {
		let (kind, target) = match place.channel {
			None => (AuditLogEventType::RoleUpdate, place.role.get()),
			Some(channel) => (AuditLogEventType::ChannelOverwriteUpdate, channel.get()),
		};
		self.on_behalf(place.guild, kind, target, by);
	}

	async fn lock_server(
		&self,
		guild: GuildId,
		role: &Role,
		order: Order<'_>,
		ends_at: Option<OffsetDateTime>,
		saved: &Saved,
	) -> Result {
		if role.permissions.contains(Permissions::ADMINISTRATOR) {
			return Err(LockdownError::Administrator);
		}
		let everyone = guild.cast::<RoleMarker>();
		let current = role.permissions & SERVER;
		let inherited = if role.id == everyone {
			Permissions::empty()
		} else {
			let everyone = self.store.read(guild, |guild| guild.roles.get(&everyone).map(|role| role.permissions));
			everyone.flatten().ok_or(LockdownError::NotReady)? & SERVER
		};
		if (current - inherited).is_empty() {
			return Err(if inherited.is_empty() { LockdownError::AlreadyLocked } else { LockdownError::EveryoneCan });
		}
		self.check_editable(guild, role)?;

		// Discord only lets her give what she has, so she cannot depend on what she
		// is about to take.
		let own = self.store.read(guild, |guild| {
			let roles = guild.me.as_ref().map(|me| &*me.roles).unwrap_or_default().iter().chain([&everyone]);
			let others = roles.filter(|id| **id != role.id).filter_map(|id| guild.roles.get(id));
			others.fold(Permissions::empty(), |all, role| all | role.permissions)
		});
		let own = own.ok_or(LockdownError::NotReady)?;
		let missing = current - own;
		if !own.contains(Permissions::ADMINISTRATOR) && !missing.is_empty() {
			return Err(LockdownError::LacksOwn(missing));
		}

		let known = match saved.current.as_ref().map(|saved| saved.lockdown.locked) {
			Some(Locked::Guild { permissions_original, .. }) => permissions_original,
			_ => Permissions::empty(),
		};
		let locked = Locked::Guild { role_id: role.id, permissions_original: current | known };
		self.credit(Place { guild, channel: None, role: role.id }, order.by);
		let apply = async {
			let request = self.http.update_role(guild, role.id).permissions(role.permissions - SERVER);
			request.reason(order.reason).await?;
			Ok(())
		};
		let is_applied = async {
			let target = self.target(Place { guild, channel: None, role: role.id }).await?;
			Ok(matches!(target, Target::Role(role) if (role.permissions & SERVER).is_empty()))
		};
		self.begin(Lockdown::new(guild, order.by, locked), ends_at, saved, order.reason, None, apply, is_applied).await
	}

	/// Returns what the role keeps, because Skyra lacks it.
	async fn lock_channel(
		&self,
		place: Place,
		channel: &Channel,
		order: Order<'_>,
		ends_at: Option<OffsetDateTime>,
		saved: &Saved,
	) -> Result<Permissions> {
		let Place { guild, role, .. } = place;
		let everyone = guild.cast::<RoleMarker>();
		let of_role = self.store.read(guild, |guild| {
			let everyone = guild.roles.get(&everyone)?.permissions;
			Some(everyone | guild.roles.get(&role)?.permissions)
		});
		let of_role = of_role.ok_or(LockdownError::NotReady)?.ok_or(LockdownError::Gone)?;
		if of_role.contains(Permissions::ADMINISTRATOR) {
			return Err(LockdownError::Administrator);
		}
		let (allow, deny) = overwrite(channel, role.cast());
		let (everyone_allow, everyone_deny) = overwrite(channel, everyone.cast());
		let has_connect = is_voice(channel) || channel.kind == ChannelType::GuildCategory;
		let wanted = if has_connect { CHAT | Permissions::CONNECT } else { CHAT };
		let effective = ((((of_role - everyone_deny) | everyone_allow) - deny) | allow) & wanted;
		if effective.is_empty() {
			return Err(LockdownError::AlreadyLocked);
		}
		self.check_channel(guild, channel)?;

		// Discord only lets her change what she has in the server. Her invite does
		// not ask for all of these, and the others matter less than talking.
		let own = self.own(guild, Some(channel))?;
		let applied = wanted & own.permissions;
		let kept = effective - applied;
		if !applied.contains(Permissions::SEND_MESSAGES) {
			return Err(LockdownError::LacksOwn(Permissions::SEND_MESSAGES));
		}
		if (effective & applied).is_empty() {
			return Err(LockdownError::LacksOwn(kept));
		}

		let grants = self.loses_access(guild, channel, role, &own, applied);
		let synced = if channel.kind == ChannelType::GuildCategory {
			let channels = self.http.guild_channels(guild).await?.model().await?;
			Some(channels.iter().filter(|child| is_synced(child, channel)).map(|child| child.id).collect::<Vec<_>>())
		} else {
			None
		};

		let mut locked = Locked::Channel {
			channel_id: channel.id,
			role_id: role,
			permissions_applied: applied,
			permissions_original_allow: allow & applied,
			permissions_original_deny: deny & applied,
			granted_access: grants,
		};
		if let Some(Locked::Channel {
			permissions_applied: known,
			permissions_original_allow: known_allow,
			permissions_original_deny: known_deny,
			granted_access,
			..
		}) = saved.current.as_ref().map(|saved| saved.lockdown.locked)
		{
			let all = applied | known;
			// Someone may have undone a part of it by hand since.
			let ours = (deny & known) - known_deny;
			locked = Locked::Channel {
				channel_id: channel.id,
				role_id: role,
				permissions_applied: all,
				permissions_original_allow: (allow & all) | (ours & known_allow),
				permissions_original_deny: (deny & all) - ours,
				granted_access: grants || granted_access,
			};
		}

		if let Some(parent) = channel.parent_id
			&& saved.others.iter().any(
				|other| matches!(other.lockdown.locked, Locked::Channel { channel_id, .. } if channel_id == parent),
			) {
			let category = match self.channel(parent).await {
				Ok(category) => Some(category),
				Err(LockdownError::Gone | LockdownError::Forbidden) => None,
				Err(error) => return Err(error),
			};
			self.record_inherited(channel, category.as_ref(), &mut saved.others.clone()).await?;
		}

		self.credit(place, order.by);
		let apply = async {
			if grants {
				self.grant_access(channel, order.reason).await?;
			}
			self.set_overwrite(channel.id, Holder::Role(role), allow - applied, deny | applied, order.reason).await
		};
		let is_applied = async {
			let target = self.target(place).await?;
			Ok(matches!(target, Target::Channel(channel) if overwrite(&channel, role.cast()).1.contains(applied)))
		};
		let granted = grants.then_some(channel.id);
		let mut lockdown = Lockdown::new(guild, order.by, locked);
		lockdown.synced_channel_ids = synced.map(|synced| {
			// Those that lost the sync during an earlier lockdown are still locked by it.
			let known = saved.current.as_ref().and_then(|saved| saved.lockdown.synced_channel_ids.clone());
			let mut all = known.unwrap_or_default();
			for channel in synced {
				if !all.contains(&channel) {
					all.push(channel);
				}
			}
			all
		});
		self.begin(lockdown, ends_at, saved, order.reason, granted, apply, is_applied).await?;
		Ok(kept)
	}

	async fn lock_thread(
		&self,
		guild: GuildId,
		thread: &Channel,
		order: Order<'_>,
		ends_at: Option<OffsetDateTime>,
		saved: &Saved,
	) -> Result {
		if is_locked(thread) {
			return Err(LockdownError::AlreadyLocked);
		}
		self.check_channel(guild, thread)?;
		let is_applied = async {
			let thread = self.http.channel(thread.id).await?.model().await?;
			Ok(is_locked(&thread))
		};
		let lockdown = Lockdown::new(guild, order.by, Locked::Thread { channel_id: thread.id });
		let apply = self.set_thread_locked(thread, true, order.reason);
		self.begin(lockdown, ends_at, saved, order.reason, None, apply, is_applied).await
	}

	/// Saves a lockdown and then applies it, so that it can always be undone.
	/// `granted` is the channel that Skyra gives herself access to.
	#[allow(clippy::too_many_arguments)]
	async fn begin(
		&self,
		lockdown: Lockdown,
		ends_at: Option<OffsetDateTime>,
		saved: &Saved,
		reason: &str,
		granted: Option<ChannelId>,
		apply: impl Future<Output = Result>,
		is_applied: impl Future<Output = Result<bool>>,
	) -> Result {
		let row = self.database.save_lockdown(&lockdown, ends_at, &saved.rows).await?;
		let Err(error) = apply.await else { return Ok(()) };
		if error.is_unclear() {
			// Discord may still be at it.
			sleep(StdDuration::from_secs(2)).await;
			match is_applied.await {
				Ok(true) => return Ok(()),
				Ok(false) => {}
				// It stays saved, in case it is locked.
				Err(_) => return Err(LockdownError::Unclear(Box::new(error))),
			}
		}

		let mut previous = saved.current.clone();
		if let Some(channel) = granted
			&& let Err(error) = self.revoke_access(channel, reason).await
		{
			tracing::warn!(guild = %lockdown.guild_id, %error, "could not take back the access to a channel");
			match previous.as_mut().map(|previous| &mut previous.lockdown.locked) {
				// That one takes it back when it ends.
				Some(Locked::Channel { granted_access, .. }) => *granted_access = true,
				_ => {
					self.database.postpone_task(row, OffsetDateTime::now_utc() + Duration::seconds(30)).await?;
					return Err(LockdownError::Forbidden);
				}
			}
		}
		match previous {
			Some(previous) => {
				self.database.save_lockdown(&previous.lockdown, previous.ends_at, &[row]).await?;
			}
			None => self.database.delete_task(row).await?,
		}
		Err(error)
	}

	/// Gives back what a lockdown took. What changed since then stays.
	async fn undo(
		&self,
		guild: GuildId,
		target: &Target,
		lockdown: &Lockdown,
		others: &mut [SavedLockdown],
		reason: &str,
	) -> Result<Undone> {
		let was_locked = match (target, lockdown.locked) {
			(Target::Role(role), Locked::Guild { permissions_original, .. }) => {
				let permissions = role.permissions | permissions_original;
				if permissions != role.permissions {
					self.http.update_role(guild, role.id).permissions(permissions).reason(reason).await?;
				}
				permissions != role.permissions
			}
			(Target::Channel(thread), Locked::Thread { .. }) => {
				let is_locked = is_locked(thread);
				if is_locked {
					self.set_thread_locked(thread, false, reason).await?;
				}
				is_locked
			}
			(Target::Channel(channel), locked @ Locked::Channel { .. }) => {
				if channel.kind == ChannelType::GuildCategory {
					return self.undo_category(guild, Some(channel), lockdown, others, reason).await;
				}
				self.undo_channel(guild, channel, None, locked, others, reason).await?
			}
			_ => false,
		};
		Ok(Undone { was_locked, ..Undone::default() })
	}

	/// Discord also unlocks the channels that are synced with the category. That
	/// leaves out those that no longer are, and includes those with a lockdown of
	/// their own, which have to stay locked. `category` is `None` if it was
	/// deleted.
	async fn undo_category(
		&self,
		guild: GuildId,
		category: Option<&Channel>,
		lockdown: &Lockdown,
		others: &mut [SavedLockdown],
		reason: &str,
	) -> Result<Undone> {
		let Locked::Channel { channel_id, role_id: role, .. } = lockdown.locked else { return Ok(Undone::default()) };
		let has_role = self.has_role(guild, role);
		// Once the category is unlocked, nothing tells which ones were synced.
		let channels = self.http.guild_channels(guild).await?.model().await?;
		let children = channels.iter().filter_map(|channel| {
			let is_inherited = lockdown.synced_channel_ids.as_ref().is_some_and(|synced| synced.contains(&channel.id));
			let parent = channel.parent_id.and_then(|parent| channels.iter().find(|channel| channel.id == parent));
			let is_synced = parent.is_some_and(|parent| is_synced(channel, parent));
			let stays_locked = has_role
				&& is_synced
				&& channel.parent_id == Some(channel_id)
				&& lockdown_of(others, channel.id, role).is_some();
			(stays_locked || is_inherited && !is_synced).then(|| Child {
				channel: channel.clone(),
				is_inherited,
				is_synced,
			})
		});
		let children = children.collect::<Vec<_>>();

		let mut undone = Undone::default();
		if let Some(category) = category {
			match self.undo_channel(guild, category, None, lockdown.locked, others, reason).await {
				Ok(was_locked) => undone.was_locked = was_locked,
				// It was deleted meanwhile, which leaves its channels.
				Err(LockdownError::Gone) => {}
				Err(error) => return Err(error),
			}
		}
		for child in children {
			let own = lockdown_of(others, child.channel.id, role).filter(|_| has_role);
			let result = match own {
				Some(own) => {
					self.undo_locked_child(guild, &child, category, lockdown.locked, own, others, reason).await
				}
				None => self.undo_channel(guild, &child.channel, category, lockdown.locked, others, reason).await,
			};
			match result {
				Ok(was_locked) => undone.was_locked |= was_locked,
				Err(LockdownError::Gone) => {}
				Err(error @ (LockdownError::Forbidden | LockdownError::Discord(_))) if !error.is_unclear() => {
					tracing::debug!(%guild, channel = %child.channel.id, %error, "could not unlock a channel of a category");
					match own.filter(|_| child.is_synced) {
						// Discord unlocked it with the category, so only locking it again
						// failed.
						Some(own) => {
							self.drop_lockdown(guild, child.channel.id, own, others, reason).await?;
							undone.channels.opened.push(child.channel.id);
						}
						None => undone.channels.locked.push(child.channel.id),
					}
				}
				Err(error) => return Err(error),
			}
		}
		if has_role {
			for channel in &undone.channels.locked {
				self.keep_locked(*channel, lockdown, others).await?;
			}
		}
		Ok(undone)
	}

	/// Deletes the lockdown of a channel that is open, which is `others[own]`.
	async fn drop_lockdown(
		&self,
		guild: GuildId,
		channel: ChannelId,
		own: usize,
		others: &mut [SavedLockdown],
		reason: &str,
	) -> Result<(), aether_db::Error> {
		let SavedLockdown { id, lockdown: Lockdown { locked, .. }, .. } = others[own];
		// Skyra may still have the access she gave herself for it.
		let undone = async {
			let channel = self.channel(channel).await?;
			self.undo_channel(guild, &channel, None, locked, others, reason).await
		};
		match undone.await {
			Err(LockdownError::Database(error)) => return Err(error),
			Err(error) => tracing::warn!(%guild, %channel, %error, "could not take back the access to a channel"),
			Ok(_) => {}
		}
		self.database.delete_task(id).await
	}

	/// Leaves what is left of a category's lockdown to one of the channel, for a
	/// moderator to end. Discord would most likely refuse it again.
	async fn keep_locked(
		&self,
		channel: ChannelId,
		category: &Lockdown,
		others: &mut [SavedLockdown],
	) -> Result<(), aether_db::Error> {
		let mut kept = category.clone();
		kept.synced_channel_ids = None;
		let Locked::Channel {
			channel_id,
			role_id,
			permissions_applied: applied,
			permissions_original_allow: original_allow,
			permissions_original_deny: original_deny,
			granted_access: access,
		} = &mut kept.locked
		else {
			return Ok(());
		};
		*channel_id = channel;
		let Some(own) = lockdown_of(others, channel, *role_id) else {
			return self.database.save_lockdown(&kept, None, &[]).await.map(drop);
		};
		let SavedLockdown { id, lockdown, .. } = &mut others[own];
		if let Locked::Channel {
			permissions_applied,
			permissions_original_allow,
			permissions_original_deny,
			granted_access,
			..
		} = &mut lockdown.locked
		{
			let missing = *applied - *permissions_applied;
			*permissions_applied |= missing;
			*permissions_original_allow |= missing & *original_allow;
			*permissions_original_deny |= missing & *original_deny;
			*granted_access |= *access;
		}
		self.database.update_lockdown(*id, lockdown).await
	}

	/// Leaves a channel to its own lockdown, which is `others[own]`, when the one
	/// of its category ends.
	#[allow(clippy::too_many_arguments)]
	async fn undo_locked_child(
		&self,
		guild: GuildId,
		child: &Child,
		category: Option<&Channel>,
		locked: Locked,
		own: usize,
		others: &mut [SavedLockdown],
		reason: &str,
	) -> Result<bool> {
		let Locked::Channel {
			role_id: role,
			permissions_applied: applied,
			permissions_original_allow: original_allow,
			permissions_original_deny: original_deny,
			channel_id,
			granted_access,
		} = locked
		else {
			return Ok(false);
		};
		let SavedLockdown { id, lockdown, .. } = &mut others[own];
		let Locked::Channel {
			permissions_applied: kept,
			permissions_original_allow: own_allow,
			permissions_original_deny: own_deny,
			granted_access: own_access,
			..
		} = &mut lockdown.locked
		else {
			return Ok(false);
		};
		let kept = *kept;
		if child.is_inherited {
			// It gives back what the channel had before its category was locked.
			let changes = (applied - original_deny) & *own_deny;
			*own_allow |= changes & original_allow;
			*own_deny -= changes;
		}
		if !child.is_synced {
			self.database.update_lockdown(*id, lockdown).await?;
			let locked = Locked::Channel {
				channel_id,
				role_id: role,
				permissions_applied: applied - kept,
				permissions_original_allow: original_allow,
				permissions_original_deny: original_deny,
				granted_access,
			};
			return self.undo_channel(guild, &child.channel, category, locked, others, reason).await;
		}

		let channel = self.channel(child.channel.id).await?;
		let grants = self.loses_access(guild, &channel, role, &self.own(guild, Some(&channel))?, kept);
		*own_access |= grants;
		self.database.update_lockdown(*id, lockdown).await?;
		if grants {
			self.grant_access(&channel, reason).await?;
		}
		let (allow, deny) = overwrite(&channel, role.cast());
		self.set_overwrite(channel.id, Holder::Role(role), allow - kept, deny | kept, reason).await?;
		Ok(false)
	}

	/// Returns whether anything was still locked. `category` is the one that the
	/// channel is in, if that matters.
	async fn undo_channel(
		&self,
		guild: GuildId,
		channel: &Channel,
		category: Option<&Channel>,
		locked: Locked,
		others: &mut [SavedLockdown],
		reason: &str,
	) -> Result<bool> {
		let Locked::Channel {
			channel_id,
			role_id,
			permissions_applied,
			permissions_original_allow,
			permissions_original_deny,
			granted_access,
		} = locked
		else {
			return Ok(false);
		};
		// The overwrite of a deleted role is gone too.
		let (allow, deny) = overwrite(channel, role_id.cast());
		let changes = (deny & permissions_applied) - permissions_original_deny;
		if !changes.is_empty() {
			let allow = allow | (changes & permissions_original_allow);
			self.set_overwrite(channel.id, Holder::Role(role_id), allow, deny - changes, reason).await?;
		}
		if granted_access {
			self.release_access(guild, channel, category, (channel_id, role_id), others, reason).await?;
		}
		Ok(!changes.is_empty())
	}

	/// Whether Skyra could not manage the channel after locking it. Without
	/// Connect, which she often gets from everyone, she could not unlock a voice
	/// channel.
	fn loses_access(&self, guild: GuildId, channel: &Channel, role: RoleId, own: &Own, applied: Permissions) -> bool {
		applied.contains(Permissions::CONNECT)
			&& (role == guild.cast() || own.roles.contains(&role))
			&& !own.permissions.contains(Permissions::ADMINISTRATOR)
			&& own.here.contains(Permissions::CONNECT)
			&& !overwrite(channel, self.me.cast()).0.contains(Permissions::CONNECT)
	}

	fn has_role(&self, guild: GuildId, role: RoleId) -> bool {
		self.store.read(guild, |guild| guild.roles.contains_key(&role)) == Some(true)
	}

	async fn grant_access(&self, channel: &Channel, reason: &str) -> Result {
		let (allow, deny) = overwrite(channel, self.me.cast());
		let (allow, deny) = (allow | Permissions::CONNECT, deny - Permissions::CONNECT);
		self.set_overwrite(channel.id, Holder::Skyra, allow, deny, reason).await
	}

	/// Takes back the access that Skyra gave herself, once no other lockdown of
	/// the channel or its category needs it. `ended` is the one that ends.
	async fn release_access(
		&self,
		guild: GuildId,
		channel: &Channel,
		category: Option<&Channel>,
		ended: (ChannelId, RoleId),
		others: &mut [SavedLockdown],
		reason: &str,
	) -> Result {
		for SavedLockdown { id, lockdown, .. } in others {
			let is_here = matches!(lockdown.locked, Locked::Channel { channel_id, role_id, .. }
				if (channel_id, role_id) != ended
					&& (channel_id == channel.id || is_inherited(channel, category, lockdown))
					&& self.has_role(guild, role_id));
			if is_here && let Locked::Channel { granted_access, .. } = &mut lockdown.locked {
				*granted_access = true;
				return Ok(self.database.update_lockdown(*id, lockdown).await?);
			}
		}
		self.revoke_access(channel.id, reason).await
	}

	async fn revoke_access(&self, channel: ChannelId, reason: &str) -> Result {
		let channel = self.channel(channel).await?;
		let (allow, deny) = overwrite(&channel, self.me.cast());
		if !allow.contains(Permissions::CONNECT) {
			return Ok(());
		}
		self.set_overwrite(channel.id, Holder::Skyra, allow - Permissions::CONNECT, deny, reason).await
	}

	async fn set_overwrite(
		&self,
		channel: ChannelId,
		holder: Holder,
		allow: Permissions,
		deny: Permissions,
		reason: &str,
	) -> Result {
		if (allow | deny).is_empty() {
			let request = self.http.delete_channel_permission(channel);
			match holder {
				Holder::Skyra => request.member(self.me).reason(reason).await?,
				Holder::Role(role) => request.role(role).reason(reason).await?,
			};
			return Ok(());
		}
		let (id, kind) = match holder {
			Holder::Skyra => (self.me.cast(), PermissionOverwriteType::Member),
			Holder::Role(role) => (role.cast(), PermissionOverwriteType::Role),
		};
		let overwrite = PermissionOverwrite { allow: Some(allow), deny: Some(deny), id, kind };
		self.http.update_channel_permission(channel, &overwrite).reason(reason).await?;
		Ok(())
	}

	async fn set_thread_locked(&self, thread: &Channel, locked: bool, reason: &str) -> Result {
		let is_archived = thread.thread_metadata.as_ref().is_some_and(|metadata| metadata.archived);
		let request = self.http.update_thread(thread.id).locked(locked);
		// Discord only changes an archived one while it is opened.
		let request = if is_archived { request.archived(false) } else { request };
		request.reason(reason).await?;
		if is_archived && let Err(error) = self.http.update_thread(thread.id).archived(true).reason(reason).await {
			tracing::debug!(%error, "could not archive a thread again");
		}
		Ok(())
	}
}

/// Whose permissions in a channel to change.
#[derive(Clone, Copy)]
enum Holder {
	Skyra,
	Role(RoleId),
}

fn overwrites(channel: &Channel) -> &[twilight_model::channel::permission_overwrite::PermissionOverwrite] {
	channel.permission_overwrites.as_deref().unwrap_or_default()
}

/// What a channel allows and denies.
fn overwrite(channel: &Channel, id: Id<GenericMarker>) -> (Permissions, Permissions) {
	let overwrite = overwrites(channel).iter().find(|overwrite| overwrite.id == id);
	overwrite.map_or((Permissions::empty(), Permissions::empty()), |overwrite| (overwrite.allow, overwrite.deny))
}

/// The lockdown of a channel for a role, by its place in `others`.
fn lockdown_of(others: &[SavedLockdown], channel: ChannelId, role: RoleId) -> Option<usize> {
	others.iter().rposition(|saved| {
		matches!(saved.lockdown.locked, Locked::Channel { channel_id, role_id, .. }
			if channel_id == channel && role_id == role)
	})
}

/// Whether a channel has the same permissions as its category, so that Discord
/// changes them along with it.
fn is_synced(channel: &Channel, category: &Channel) -> bool {
	let has_all = |a: &Channel, b: &Channel| {
		overwrites(a).iter().all(|entry| (entry.allow, entry.deny) == overwrite(b, entry.id))
	};
	channel.parent_id == Some(category.id) && has_all(channel, category) && has_all(category, channel)
}

/// Whether the lockdown of a category locked a channel too, even if that is no
/// longer synced with it.
fn is_inherited(channel: &Channel, category: Option<&Channel>, lockdown: &Lockdown) -> bool {
	if lockdown.synced_channel_ids.as_ref().is_some_and(|synced| synced.contains(&channel.id)) {
		return true;
	}
	// It may have been created or synced after the category was locked. Having
	// the same permissions for the role is not enough, as it may be on purpose.
	let Locked::Channel { channel_id, .. } = lockdown.locked else { return false };
	category.is_some_and(|category| category.id == channel_id && is_synced(channel, category))
}

fn is_voice(channel: &Channel) -> bool {
	matches!(channel.kind, ChannelType::GuildVoice | ChannelType::GuildStageVoice)
}

fn is_locked(thread: &Channel) -> bool {
	thread.thread_metadata.as_ref().is_some_and(|metadata| metadata.locked)
}
