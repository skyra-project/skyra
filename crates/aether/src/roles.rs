//! Roles that Skyra gives when members react to a message, and the roles of the
//! restrictions.

use std::{collections::HashSet, sync::Arc, time::Duration};

use aether_db::GuildSettings;
use aether_store::Guild;
use twilight_http::request::AuditLogReason;
use twilight_model::{
	channel::{
		ChannelType,
		message::EmojiReactionType,
		permission_overwrite::{PermissionOverwrite as Overwrite, PermissionOverwriteType as OverwriteType},
	},
	gateway::GatewayReaction,
	guild::Permissions,
	http::permission_overwrite::{PermissionOverwrite, PermissionOverwriteType},
	id::{
		Id,
		marker::{ChannelMarker, GuildMarker, RoleMarker, UserMarker},
	},
};

use crate::{
	bot::Bot,
	moderation::{ModerationError, Restriction},
	render::roles as render,
	settings::{encode_emoji, is_same_emoji},
};

type GuildId = Id<GuildMarker>;
type RoleId = Id<RoleMarker>;
type UserId = Id<UserMarker>;

/// The most roles that a guild can have.
const MAXIMUM_ROLES: usize = 250;
/// How long the notice about a role that Skyra may not give stays.
const NOTICE_LIFETIME: Duration = Duration::from_secs(30);

impl Bot {
	/// Gives or takes the role of a reaction on another task. Called on the
	/// shard's task.
	pub fn react(self: &Arc<Self>, reaction: &GatewayReaction, is_added: bool) {
		let Some(guild) = reaction.guild_id else { return };
		let is_bot = reaction.user_id == self.me || reaction.member.as_ref().is_some_and(|member| member.user.bot);
		if is_bot || self.settings.cached(guild).is_some_and(|settings| role_of(&settings, reaction).is_none()) {
			return;
		}
		// Someone can add and remove it at once.
		let turn = self.targets.queue(guild, reaction.user_id);
		let (bot, reaction) = (Arc::clone(self), reaction.clone());
		self.tasks.spawn(async move {
			let _lock = turn.await;
			match bot.set_reaction_role(guild, &reaction, is_added).await {
				// Someone who leaves loses their reactions' roles anyway.
				Ok(()) | Err(ModerationError::NotMember) => {}
				Err(ModerationError::Forbidden) if is_added => bot.explain_reaction(guild, &reaction),
				Err(error) => tracing::warn!(%guild, %error, "could not change the role of a reaction"),
			}
		});
	}

	/// Tells the member that Skyra may not give the role, for a moment.
	fn explain_reaction(self: &Arc<Self>, guild: GuildId, reaction: &GatewayReaction) {
		let (channel, user) = (reaction.channel_id, reaction.user_id);
		// One is enough when many react.
		if !self.can_write(guild, channel) || !self.notices.lock().insert(channel) {
			return;
		}
		let bot = Arc::clone(self);
		// A stopping process does not wait for this one.
		tokio::spawn(async move {
			bot.post_for(channel, &render::cannot_react(user), user, NOTICE_LIFETIME).await;
			bot.notices.lock().remove(&channel);
		});
	}

	/// Needs the turn of the user.
	async fn set_reaction_role(
		&self,
		guild: GuildId,
		reaction: &GatewayReaction,
		is_added: bool,
	) -> Result<(), ModerationError> {
		let settings = self.settings.get(guild).await?;
		let Some(role) = role_of(&settings, reaction) else { return Ok(()) };
		let user = reaction.user_id;
		if !is_added {
			return self.set_role(guild, user, role, false, render::REACTION).await;
		}
		let mut others = others_of_sets(&settings, role);
		let mut has_role = false;
		if !others.is_empty() {
			// The event may be older than another reaction's change.
			let member = self.http.guild_member(guild, user).await?.model().await?;
			others.retain(|other| member.roles.contains(other));
			has_role = member.roles.contains(&role);
		}
		let others = others.into_iter().collect::<Vec<_>>();
		self.swap_roles(guild, user, (role, has_role), &others, render::REACTION).await.map_err(
			|(_, error)| match error {
				ModerationError::RoleAbove | ModerationError::RoleManaged => ModerationError::Forbidden,
				error => error,
			},
		)
	}

	/// Gives a role and takes the ones that nobody can have together with it, or
	/// leaves the member as they were and returns the role that failed. The role
	/// comes with whether they already have it. Needs the turn of the user.
	pub async fn swap_roles(
		&self,
		guild: GuildId,
		user: UserId,
		(role, has_role): (RoleId, bool),
		others: &[RoleId],
		reason: &str,
	) -> Result<(), (RoleId, ModerationError)> {
		for other in others {
			self.check_role(guild, *other).map_err(|error| (*other, error))?;
		}
		if !has_role {
			self.set_role(guild, user, role, true, reason).await.map_err(|error| (role, error))?;
		}
		for (index, other) in others.iter().enumerate() {
			let Err(error) = self.set_role(guild, user, *other, false, reason).await else { continue };
			let given_back = others[..index].iter().map(|taken| (*taken, true));
			for (role, give) in given_back.chain((!has_role).then_some((role, false))) {
				if let Err(error) = self.set_role(guild, user, role, give, reason).await {
					tracing::warn!(%guild, %error, "could not undo a change of roles");
				}
			}
			return Err((*other, error));
		}
		Ok(())
	}

	/// Removes a deleted role from the settings.
	pub fn forget_role(self: &Arc<Self>, guild: GuildId, role: RoleId) {
		let bot = Arc::clone(self);
		self.tasks.spawn(async move {
			let result = async {
				let mut settings = bot.settings.edit(guild).await?;
				settings.forget_role(role);
				settings.save().await
			};
			if let Err(error) = result.await {
				tracing::error!(%guild, %error, "could not remove a deleted role from the settings");
			}
		});
	}
}

/// The role that the reaction is for. The ones for the message go before the
/// ones for its whole channel.
fn role_of(settings: &GuildSettings, reaction: &GatewayReaction) -> Option<RoleId> {
	if settings.reaction_roles.is_empty() {
		return None;
	}
	let emoji = match &reaction.emoji {
		EmojiReactionType::Custom { id, .. } => format!("s{id}"),
		EmojiReactionType::Unicode { name } => encode_emoji(name),
	};
	let entries = settings.reaction_roles.iter().filter(|entry| {
		entry.channel == reaction.channel_id
			&& entry.message.is_none_or(|message| message == reaction.message_id)
			&& is_same_emoji(&entry.emoji, &emoji)
	});
	entries.min_by_key(|entry| entry.message.is_none()).map(|entry| entry.role)
}

/// The roles that nobody can have together with this one.
pub fn others_of_sets(settings: &GuildSettings, role: RoleId) -> HashSet<RoleId> {
	let sets = settings.roles_unique_role_sets.iter().filter(|set| set.roles.contains(&role));
	sets.flat_map(|set| set.roles.iter().copied()).filter(|other| *other != role).collect()
}

#[derive(Debug, thiserror::Error)]
pub enum SetupError {
	/// Nobody knows which of the actions gave it to the members who have it.
	#[error("the current role belongs to another action too")]
	Shared,
	/// A member with either of the actions would get both.
	#[error("the role belongs to another action")]
	InUse(RoleId),
	#[error("the guild cannot have more roles")]
	TooManyRoles,
	#[error(transparent)]
	Other(#[from] ModerationError),
}

impl From<aether_db::Error> for SetupError {
	fn from(error: aether_db::Error) -> Self {
		Self::Other(error.into())
	}
}

impl From<twilight_http::Error> for SetupError {
	fn from(error: twilight_http::Error) -> Self {
		Self::Other(error.into())
	}
}

impl From<twilight_http::response::DeserializeBodyError> for SetupError {
	fn from(error: twilight_http::response::DeserializeBodyError) -> Self {
		Self::Other(error.into())
	}
}

/// The role of a restriction, and what could not be changed for it.
pub struct Setup {
	pub role: RoleId,
	pub failed_channels: usize,
	/// Those who still have the previous role.
	pub failed_members: Vec<UserId>,
}

impl Bot {
	/// Makes the role of a restriction work in every channel. Without
	/// `selected`, it is the current one, or a new one.
	pub async fn set_up_restriction(
		&self,
		guild: GuildId,
		restriction: Restriction,
		selected: Option<RoleId>,
		reason: &str,
	) -> Result<Setup, SetupError> {
		let settings = self.settings.get(guild).await?;
		let current = restriction.role(&settings);
		if let Some(role) = selected {
			check_not_shared(&settings, restriction, role)?;
		}
		let existing =
			current.filter(|role| self.store.read(guild, |guild| guild.roles.contains_key(role)) == Some(true));
		let role = match selected.or(existing) {
			Some(role) => role,
			None => self.create_role(guild, restriction, reason).await?,
		};

		let changes = self.store.read(guild, |guild| overwrites(guild, self.me, restriction, role)).unwrap_or_default();
		let mut failed_channels = 0;
		for (channel, overwrite) in changes {
			let result = match &overwrite {
				Some(overwrite) => self.http.update_channel_permission(channel, overwrite).reason(reason).await,
				None => {
					failed_channels += 1;
					continue;
				}
			};
			if let Err(error) = result {
				tracing::debug!(%guild, %channel, %error, "could not set up a channel");
				failed_channels += 1;
			}
		}

		// The channels are ready before anyone gets the new role.
		let failed_members = self.replace_role(guild, restriction, role, reason).await?;
		Ok(Setup { role, failed_channels, failed_members })
	}

	async fn create_role(&self, guild: GuildId, restriction: Restriction, reason: &str) -> Result<RoleId, SetupError> {
		if self.store.read(guild, |guild| guild.roles.len() >= MAXIMUM_ROLES) == Some(true) {
			return Err(SetupError::TooManyRoles);
		}
		let request = self.http.create_role(guild).name(restriction.role_name()).permissions(Permissions::empty());
		let role = request.reason(reason).await?.model().await?.id;
		let mut settings = self.settings.edit(guild).await?;
		*restriction.role_mut(&mut settings) = Some(role);
		settings.save().await?;
		Ok(role)
	}

	/// Changes the role, and gives it to those who are restricted. Lifting the
	/// restriction would not find the previous one.
	async fn replace_role(
		&self,
		guild: GuildId,
		restriction: Restriction,
		role: RoleId,
		reason: &str,
	) -> Result<Vec<UserId>, SetupError> {
		let mut settings = self.settings.edit(guild).await?;
		check_not_shared(&settings, restriction, role)?;
		let previous = restriction.role_mut(&mut settings).replace(role);
		if let Some(previous) = previous.filter(|previous| *previous != role) {
			settings.replace_sticky(previous, role);
		}
		let settings = settings.save().await?;

		// Some may be left from an earlier time.
		let restricted = settings.sticky_roles.iter().filter(|sticky| sticky.roles.contains(&role));
		let restricted = restricted.map(|sticky| (sticky.user, settings.replaced(sticky.user, role)));
		let (mut moved, mut failed) = (Vec::new(), Vec::new());
		for (user, replaced) in restricted.filter(|(_, replaced)| !replaced.is_empty()) {
			let _lock = self.targets.lock(guild, user).await;
			match self.move_member(guild, user, &replaced, role, reason).await {
				// They get the new role if they come back.
				Ok(()) | Err(ModerationError::NotMember) => moved.push(user),
				Err(error) => {
					tracing::warn!(%guild, %error, "could not replace the role of a restricted member");
					failed.push(user);
				}
			}
		}
		if !moved.is_empty() {
			let mut settings = self.settings.edit(guild).await?;
			for user in moved {
				settings.forget_replaced(user, role);
			}
			settings.save().await?;
		}
		Ok(failed)
	}

	async fn move_member(
		&self,
		guild: GuildId,
		user: UserId,
		previous: &[RoleId],
		role: RoleId,
		reason: &str,
	) -> Result<(), ModerationError> {
		let mut roles = self.http.guild_member(guild, user).await?.model().await?.roles;
		if !roles.iter().any(|role| previous.contains(role)) {
			return Ok(());
		}
		roles.retain(|other| !previous.contains(other) && *other != role);
		// A moderator may have lifted it meanwhile.
		let settings = self.settings.get(guild).await?;
		if settings.sticky_roles.iter().any(|sticky| sticky.user == user && sticky.roles.contains(&role)) {
			roles.push(role);
		}
		self.http.update_guild_member(guild, user).roles(&roles).reason(reason).await?;
		Ok(())
	}
}

/// Nobody can tell which restriction a member has if they share the role.
fn check_not_shared(settings: &GuildSettings, restriction: Restriction, role: RoleId) -> Result<(), SetupError> {
	let is_shared = |role| {
		let mut others = Restriction::ALL.into_iter().filter(|other| *other != restriction);
		settings.roles_muted == Some(role) || others.any(|other| other.role(settings) == Some(role))
	};
	let current = restriction.role(settings);
	if current == Some(role) {
		return Ok(());
	}
	if is_shared(role) {
		return Err(SetupError::InUse(role));
	}
	let Some(current) = current else { return Ok(()) };
	let is_used = settings.sticky_roles.iter().any(|sticky| sticky.roles.contains(&current));
	if is_shared(current) && is_used { Err(SetupError::Shared) } else { Ok(()) }
}

/// What the role needs in each channel that does not have it yet, or `None`
/// where Skyra may not change it.
fn overwrites(
	guild: &Guild,
	me: UserId,
	restriction: Restriction,
	role: RoleId,
) -> Vec<(Id<ChannelMarker>, Option<PermissionOverwrite>)> {
	let (text, voice) = restriction.denies();
	let changes = guild.channels.iter().filter_map(|(id, channel)| {
		let has_voice =
			matches!(channel.kind, ChannelType::GuildVoice | ChannelType::GuildStageVoice | ChannelType::GuildCategory);
		let denied = if has_voice { text | voice } else { text };
		let is_role = |overwrite: &&Overwrite| overwrite.kind == OverwriteType::Role && overwrite.id == role.cast();
		let (allow, deny) = channel
			.permission_overwrites
			.iter()
			.find(is_role)
			.map_or((Permissions::empty(), Permissions::empty()), |overwrite| (overwrite.allow, overwrite.deny));
		if channel.kind.is_thread() || channel.kind == ChannelType::GuildDirectory || deny.contains(denied) {
			return None;
		}
		let mut needed = Permissions::VIEW_CHANNEL | Permissions::MANAGE_ROLES;
		needed.set(Permissions::CONNECT, has_voice && channel.kind != ChannelType::GuildCategory);
		let permissions = guild.me.as_ref().and_then(|member| guild.permissions_in(me, &member.roles, *id));
		let overwrite = PermissionOverwrite {
			allow: Some(allow - denied),
			deny: Some(deny | denied),
			id: role.cast(),
			kind: PermissionOverwriteType::Role,
		};
		Some((*id, permissions.is_none_or(|permissions| permissions.contains(needed)).then_some(overwrite)))
	});
	changes.collect()
}
