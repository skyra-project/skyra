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

	pub async fn unlock(&self, place: Place, order: Order<'_>, unknown: Unknown) -> Result {
		let _lock = self.lockdowns.lock(place.guild).await;
		let target = self.target(place).await?;
		let saved = self.saved(place).await?;
		match &target {
			Target::Role(role) => self.check_editable(place.guild, role)?,
			Target::Channel(channel) => self.check_channel(place.guild, channel)?,
		}
		let locked = match (&target, saved.current.as_ref().map(|saved| saved.lockdown.locked)) {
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
		let was_locked = self.undo(place.guild, &target, locked, &saved.others, order.reason).await?;
		for row in saved.rows {
			self.database.delete_task(row).await?;
		}
		if was_locked { Ok(()) } else { Err(LockdownError::NotLocked) }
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
		let saved = self.saved(place).await?;
		if !saved.rows.contains(&due.id) {
			return Ok(());
		}
		let Some(current) = saved.current.filter(|current| current.id == due.id) else {
			return self.database.delete_task(due.id).await;
		};
		let undone = async {
			let target = self.target(place).await?;
			self.undo(guild, &target, current.lockdown.locked, &saved.others, reason).await
		};
		match undone.await {
			Ok(_) | Err(LockdownError::Gone) => self.database.delete_task(due.id).await,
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

	async fn target(&self, place: Place) -> Result<Target> {
		if let Some(channel) = place.channel {
			return Ok(Target::Channel(Box::new(self.http.channel(channel).await?.model().await?)));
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

		// Without Connect, which she often gets from everyone, she could not unlock
		// a voice channel.
		let is_hers = role == everyone || own.roles.contains(&role);
		let own_overwrite = overwrite(channel, self.me.cast());
		let grants = applied.contains(Permissions::CONNECT)
			&& is_hers
			&& !own.permissions.contains(Permissions::ADMINISTRATOR)
			&& own.here.contains(Permissions::CONNECT)
			&& !own_overwrite.0.contains(Permissions::CONNECT);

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

		self.credit(place, order.by);
		let apply = async {
			if grants {
				let (allow, deny) = (own_overwrite.0 | Permissions::CONNECT, own_overwrite.1 - Permissions::CONNECT);
				self.set_overwrite(channel.id, Holder::Skyra, allow, deny, order.reason).await?;
			}
			self.set_overwrite(channel.id, Holder::Role(role), allow - applied, deny | applied, order.reason).await
		};
		let is_applied = async {
			let target = self.target(place).await?;
			Ok(matches!(target, Target::Channel(channel) if overwrite(&channel, role.cast()).1.contains(applied)))
		};
		let granted = grants.then_some(channel.id);
		let lockdown = Lockdown::new(guild, order.by, locked);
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

	/// Gives back what a lockdown took. What changed since then stays. Returns
	/// whether anything was still locked.
	async fn undo(
		&self,
		guild: GuildId,
		target: &Target,
		locked: Locked,
		others: &[SavedLockdown],
		reason: &str,
	) -> Result<bool> {
		match (target, locked) {
			(Target::Role(role), Locked::Guild { permissions_original, .. }) => {
				let permissions = role.permissions | permissions_original;
				if permissions == role.permissions {
					return Ok(false);
				}
				self.http.update_role(guild, role.id).permissions(permissions).reason(reason).await?;
				Ok(true)
			}
			(Target::Channel(thread), Locked::Thread { .. }) => {
				let is_locked = is_locked(thread);
				if is_locked {
					self.set_thread_locked(thread, false, reason).await?;
				}
				Ok(is_locked)
			}
			(
				Target::Channel(channel),
				Locked::Channel {
					role_id,
					permissions_applied,
					permissions_original_allow,
					permissions_original_deny,
					granted_access,
					..
				},
			) => {
				// The overwrite of a deleted role is gone too.
				let (allow, deny) = overwrite(channel, role_id.cast());
				let changes = (deny & permissions_applied) - permissions_original_deny;
				if !changes.is_empty() {
					let allow = allow | (changes & permissions_original_allow);
					self.set_overwrite(channel.id, Holder::Role(role_id), allow, deny - changes, reason).await?;
				}
				if granted_access {
					self.release_access(guild, channel, others, reason).await?;
				}
				Ok(!changes.is_empty())
			}
			_ => Ok(false),
		}
	}

	/// Takes back the access that Skyra gave herself, once no other lockdown of
	/// the channel needs it.
	async fn release_access(
		&self,
		guild: GuildId,
		channel: &Channel,
		others: &[SavedLockdown],
		reason: &str,
	) -> Result {
		let exists = |role| self.store.read(guild, |guild| guild.roles.contains_key(&role)) == Some(true);
		for other in others {
			let mut lockdown = other.lockdown.clone();
			if let Locked::Channel { channel_id, role_id, granted_access, .. } = &mut lockdown.locked
				&& *channel_id == channel.id
				&& exists(*role_id)
			{
				*granted_access = true;
				self.database.save_lockdown(&lockdown, other.ends_at, &[other.id]).await?;
				return Ok(());
			}
		}
		self.revoke_access(channel.id, reason).await
	}

	async fn revoke_access(&self, channel: ChannelId, reason: &str) -> Result {
		let channel = self.http.channel(channel).await?.model().await?;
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

fn is_voice(channel: &Channel) -> bool {
	matches!(channel.kind, ChannelType::GuildVoice | ChannelType::GuildStageVoice)
}

fn is_locked(thread: &Channel) -> bool {
	thread.thread_metadata.as_ref().is_some_and(|metadata| metadata.locked)
}
