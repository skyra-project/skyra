use std::collections::HashMap;

use compact_str::CompactString;
use serde::{Deserialize, Serialize};
use twilight_model::{
	channel::{Channel as ModelChannel, ChannelFlags, ChannelType, permission_overwrite::PermissionOverwrite},
	gateway::payload::incoming::GuildUpdate,
	guild::{
		AfkTimeout, DefaultMessageNotificationLevel, Emoji as ModelEmoji, ExplicitContentFilter, Guild as ModelGuild,
		GuildFeature, MfaLevel, Permissions, PremiumTier, Role as ModelRole, SystemChannelFlags, VerificationLevel,
	},
	id::{
		Id,
		marker::{ChannelMarker, EmojiMarker, RoleMarker, UserMarker},
	},
	util::ImageHash,
	voice::VoiceState as ModelVoiceState,
};

use crate::Before;

/// The guild fields read by the server log, the API and permission checks.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct GuildMeta {
	pub afk_channel_id: Option<Id<ChannelMarker>>,
	pub afk_timeout: AfkTimeout,
	pub banner: Option<ImageHash>,
	pub default_message_notifications: DefaultMessageNotificationLevel,
	pub description: Option<Box<str>>,
	pub discovery_splash: Option<ImageHash>,
	pub explicit_content_filter: ExplicitContentFilter,
	pub features: Box<[GuildFeature]>,
	pub icon: Option<ImageHash>,
	pub max_members: Option<u64>,
	/// Kept current from member events. `GUILD_UPDATE` does not carry it.
	pub member_count: u64,
	pub mfa_level: MfaLevel,
	pub name: Box<str>,
	pub owner_id: Id<UserMarker>,
	pub preferred_locale: CompactString,
	pub premium_subscription_count: u64,
	pub premium_tier: PremiumTier,
	pub public_updates_channel_id: Option<Id<ChannelMarker>>,
	pub rules_channel_id: Option<Id<ChannelMarker>>,
	pub splash: Option<ImageHash>,
	pub system_channel_flags: SystemChannelFlags,
	pub system_channel_id: Option<Id<ChannelMarker>>,
	pub vanity_url_code: Option<Box<str>>,
	pub verification_level: VerificationLevel,
	pub widget_channel_id: Option<Id<ChannelMarker>>,
	pub widget_enabled: bool,
}

/// `Guild` and `PartialGuild` share these fields but no trait.
macro_rules! guild_meta {
	($guild:expr, $member_count:expr) => {
		GuildMeta {
			afk_channel_id: $guild.afk_channel_id,
			afk_timeout: $guild.afk_timeout,
			banner: $guild.banner,
			default_message_notifications: $guild.default_message_notifications,
			description: $guild.description.as_deref().map(Into::into),
			discovery_splash: $guild.discovery_splash,
			explicit_content_filter: $guild.explicit_content_filter,
			features: $guild.features.as_slice().into(),
			icon: $guild.icon,
			max_members: $guild.max_members,
			member_count: $member_count,
			mfa_level: $guild.mfa_level,
			name: $guild.name.as_str().into(),
			owner_id: $guild.owner_id,
			preferred_locale: $guild.preferred_locale.as_str().into(),
			premium_subscription_count: $guild.premium_subscription_count.unwrap_or_default(),
			premium_tier: $guild.premium_tier,
			public_updates_channel_id: $guild.public_updates_channel_id,
			rules_channel_id: $guild.rules_channel_id,
			splash: $guild.splash,
			system_channel_flags: $guild.system_channel_flags,
			system_channel_id: $guild.system_channel_id,
			vanity_url_code: $guild.vanity_url_code.as_deref().map(Into::into),
			verification_level: $guild.verification_level,
			widget_channel_id: $guild.widget_channel_id,
			widget_enabled: $guild.widget_enabled.unwrap_or_default(),
		}
	};
}

impl GuildMeta {
	pub(crate) fn from_create(guild: &ModelGuild) -> Self {
		guild_meta!(guild, guild.member_count.unwrap_or_default())
	}

	pub(crate) fn from_update(guild: &GuildUpdate, member_count: u64) -> Self {
		guild_meta!(guild, member_count)
	}
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Role {
	pub color: u32,
	pub hoist: bool,
	pub managed: bool,
	pub mentionable: bool,
	pub name: CompactString,
	pub permissions: Permissions,
	pub position: i32,
}

impl From<&ModelRole> for Role {
	fn from(role: &ModelRole) -> Self {
		Self {
			color: role.colors.primary_color,
			hoist: role.hoist,
			managed: role.managed,
			mentionable: role.mentionable,
			name: role.name.as_str().into(),
			permissions: role.permissions,
			position: role.position.try_into().unwrap_or(i32::MAX),
		}
	}
}

/// A channel or an active thread. Archived threads are not kept: Discord does
/// not send them on connect either, and a new message unarchives a thread first.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Channel {
	pub bitrate: Option<u32>,
	pub kind: ChannelType,
	/// `None` when Skyra cannot view the channel. Discord then hides the name
	/// and most other fields, so logs must not compare them.
	pub name: Option<CompactString>,
	pub nsfw: bool,
	pub parent_id: Option<Id<ChannelMarker>>,
	pub permission_overwrites: Box<[PermissionOverwrite]>,
	pub position: i32,
	pub rate_limit_per_user: u16,
	pub topic: Option<Box<str>>,
	pub user_limit: Option<u32>,
}

impl From<&ModelChannel> for Channel {
	fn from(channel: &ModelChannel) -> Self {
		let obfuscated = channel.flags.is_some_and(|flags| flags.contains(ChannelFlags::CHANNEL_OBFUSCATED));
		Self {
			bitrate: channel.bitrate,
			kind: channel.kind,
			name: channel.name.as_deref().filter(|_| !obfuscated).map(Into::into),
			nsfw: channel.nsfw.unwrap_or_default(),
			parent_id: channel.parent_id,
			permission_overwrites: channel.permission_overwrites.as_deref().unwrap_or_default().into(),
			position: channel.position.unwrap_or_default(),
			rate_limit_per_user: channel.rate_limit_per_user.unwrap_or_default(),
			topic: channel.topic.as_deref().map(Into::into),
			user_limit: channel.user_limit,
		}
	}
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Emoji {
	pub id: Id<EmojiMarker>,
	pub animated: bool,
	pub available: bool,
	pub managed: bool,
	pub name: CompactString,
	pub require_colons: bool,
	/// Who can use it. Without any, everybody can.
	#[serde(default)]
	pub roles: Box<[Id<RoleMarker>]>,
}

impl From<&ModelEmoji> for Emoji {
	fn from(emoji: &ModelEmoji) -> Self {
		Self {
			id: emoji.id,
			animated: emoji.animated,
			available: emoji.available,
			managed: emoji.managed,
			name: emoji.name.as_str().into(),
			require_colons: emoji.require_colons,
			roles: emoji.roles.as_slice().into(),
		}
	}
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct VoiceState {
	pub channel_id: Id<ChannelMarker>,
	/// Muted by a moderator, not by the user.
	pub mute: bool,
}

impl VoiceState {
	/// Returns `None` when the user is not connected.
	pub(crate) fn from_model(state: &ModelVoiceState) -> Option<Self> {
		Some(Self { channel_id: state.channel_id?, mute: state.mute })
	}
}

/// The users connected to a guild's voice channels.
#[derive(Debug, Default)]
pub struct VoiceStates {
	states: HashMap<Id<UserMarker>, VoiceState>,
	/// Discord only lists them when the guild connects. Until then, users who
	/// were connected before are missing.
	is_complete: bool,
}

impl VoiceStates {
	pub(crate) fn from_create(guild: &ModelGuild) -> Self {
		let states =
			guild.voice_states.iter().filter_map(|state| Some((state.user_id, VoiceState::from_model(state)?)));
		Self { states: states.collect(), is_complete: true }
	}

	pub(crate) fn apply(&mut self, state: &ModelVoiceState) -> Before {
		let previous = match VoiceState::from_model(state) {
			Some(next) => self.states.insert(state.user_id, next),
			None => self.states.remove(&state.user_id),
		};
		if previous.is_none() && !self.is_complete { Before::Unknown } else { Before::VoiceState(previous) }
	}

	pub fn iter(&self) -> impl Iterator<Item = (Id<UserMarker>, VoiceState)> {
		self.states.iter().map(|(user, state)| (*user, *state))
	}
}

/// The highest role by Discord's order: position first, then the older ID.
pub(crate) fn role_order(id: Id<RoleMarker>, role: &Role) -> (i32, std::cmp::Reverse<Id<RoleMarker>>) {
	(role.position, std::cmp::Reverse(id))
}
