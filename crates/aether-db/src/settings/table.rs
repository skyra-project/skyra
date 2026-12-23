use std::sync::LazyLock;

use compact_str::CompactString;
use serde::Serialize;
use serde_json::Value;
use sqlx::{Postgres, QueryBuilder, postgres::PgRow};
use twilight_model::id::{
	Id,
	marker::{ChannelMarker, GuildMarker, RoleMarker},
};

use super::{
	field::{Field, List, ReactionRole, StickyRoles, UniqueRoleSet},
	key::{InvalidValue, Key, Kind, Problem, camel_case},
};
use crate::Result;

type ChannelId = Id<ChannelMarker>;
type GuildId = Id<GuildMarker>;
type RoleId = Id<RoleMarker>;

const FIVE_YEARS: i64 = 5 * 365 * 24 * 60 * 60 * 1000;

macro_rules! or_default {
	() => {
		Default::default()
	};
	($default:expr) => {
		$default
	};
}

macro_rules! settings {
	($($field:ident: $type:ty $(= $default:expr)? => $column:literal, $kind:expr;)*) => {
		/// Serialises to the API's settings object.
		#[derive(Clone, Debug, PartialEq, Serialize)]
		#[serde(rename_all = "camelCase")]
		pub struct GuildSettings {
			$(pub $field: $type,)*
		}

		impl Default for GuildSettings {
			fn default() -> Self {
				Self { $($field: or_default!($($default)?),)* }
			}
		}

		pub(super) const COLUMNS: &str = concat!($("\"", $column, "\", ",)* "\"id\"");

		pub static KEYS: LazyLock<Vec<Key>> = LazyLock::new(|| {
			#[allow(clippy::enum_glob_use)]
			use Kind::*;
			let mut keys = vec![$(Key { index: 0, name: $column, property: camel_case(stringify!($field)), kind: $kind }),*];
			for (index, key) in keys.iter_mut().enumerate() {
				key.index = index;
			}
			keys
		});

		impl GuildSettings {
			pub(super) fn read(row: &PgRow) -> Result<Self> {
				Ok(Self { $($field: Field::read(row, $column)?,)* })
			}

			/// The columns whose values differ, each with a function that binds
			/// the new value.
			pub(super) fn changes(&self, previous: &Self) -> Vec<Change> {
				let mut changes = Vec::<Change>::new();
				$(if self.$field != previous.$field {
					changes.push(($column, |settings, query| settings.$field.bind(query)));
				})*
				changes
			}

			/// Sets a value from JSON. `null` resets it to its default.
			pub fn set(&mut self, key: &'static Key, value: Value) -> Result<(), InvalidValue> {
				key.check(&value).and_then(|()| {
					let mut index = 0;
					$(if index == key.index {
						self.$field = if value.is_null() {
							or_default!($($default)?)
						} else {
							serde_json::from_value(value.clone()).map_err(|_| Problem::Type { value })?
						};
						return Ok(());
					}
					index += 1;)*
					unreachable!("key {index} is not in the table")
				}).map_err(|problem| InvalidValue { key, problem })
			}
		}
	};
}

pub(super) type Change = (&'static str, fn(&GuildSettings, &mut QueryBuilder<Postgres>));

// Left out, because Aether has no message commands or permission nodes: the
// prefix, disabled commands and channels, command auto-delete, and permission
// columns. `selfmod.reactions.maximum` was never used.
settings! {
	language: CompactString = CompactString::const_new("en-US") => "language", Language;
	channels_media_only: List<ChannelId> => "channels.media-only", TextChannel;
	channels_logs_moderation: Option<ChannelId> => "channels.logs.moderation", TextChannel;
	channels_logs_image: Option<ChannelId> => "channels.logs.image", TextChannel;
	channels_logs_member_add: Option<ChannelId> => "channels.logs.member-add", TextChannel;
	channels_logs_member_remove: Option<ChannelId> => "channels.logs.member-remove", TextChannel;
	channels_logs_member_nickname_update: Option<ChannelId> => "channels.logs.member-nickname-update", TextChannel;
	channels_logs_member_username_update: Option<ChannelId> => "channels.logs.member-username-update", TextChannel;
	channels_logs_member_roles_update: Option<ChannelId> => "channels.logs.member-roles-update", TextChannel;
	channels_logs_message_delete: Option<ChannelId> => "channels.logs.message-delete", TextChannel;
	channels_logs_message_delete_nsfw: Option<ChannelId> => "channels.logs.message-delete-nsfw", TextChannel;
	channels_logs_message_update: Option<ChannelId> => "channels.logs.message-update", TextChannel;
	channels_logs_message_update_nsfw: Option<ChannelId> => "channels.logs.message-update-nsfw", TextChannel;
	channels_logs_prune: Option<ChannelId> => "channels.logs.prune", TextChannel;
	channels_logs_reaction: Option<ChannelId> => "channels.logs.reaction", TextChannel;
	channels_logs_role_create: Option<ChannelId> => "channels.logs.role-create", TextChannel;
	channels_logs_role_update: Option<ChannelId> => "channels.logs.role-update", TextChannel;
	channels_logs_role_delete: Option<ChannelId> => "channels.logs.role-delete", TextChannel;
	channels_logs_channel_create: Option<ChannelId> => "channels.logs.channel-create", TextChannel;
	channels_logs_channel_update: Option<ChannelId> => "channels.logs.channel-update", TextChannel;
	channels_logs_channel_delete: Option<ChannelId> => "channels.logs.channel-delete", TextChannel;
	channels_logs_emoji_create: Option<ChannelId> => "channels.logs.emoji-create", TextChannel;
	channels_logs_emoji_update: Option<ChannelId> => "channels.logs.emoji-update", TextChannel;
	channels_logs_emoji_delete: Option<ChannelId> => "channels.logs.emoji-delete", TextChannel;
	channels_logs_server_update: Option<ChannelId> => "channels.logs.server-update", TextChannel;
	channels_logs_voice_channel: Option<ChannelId> => "channels.logs.voice-activity", TextChannel;
	channels_ignore_all: List<ChannelId> => "channels.ignore.all", TextChannel;
	channels_ignore_message_edit: List<ChannelId> => "channels.ignore.message-edit", TextChannel;
	channels_ignore_message_delete: List<ChannelId> => "channels.ignore.message-delete", TextChannel;
	channels_ignore_reaction_add: List<ChannelId> => "channels.ignore.reaction-add", TextChannel;
	events_ban_add: bool => "events.ban-add", Boolean;
	events_ban_remove: bool => "events.ban-remove", Boolean;
	events_twemoji_reactions: bool => "events.twemoji-reactions", Boolean;
	messages_ignore_channels: List<ChannelId> => "messages.ignore-channels", TextChannel;
	messages_moderation_dm: bool => "messages.moderation-dm", Boolean;
	messages_moderation_reason_display: bool = true => "messages.moderation-reason-display", Boolean;
	messages_moderation_message_display: bool = true => "messages.moderation-message-display", Boolean;
	messages_moderator_name_display: bool = true => "messages.moderator-name-display", Boolean;
	names_clean: bool => "names.clean", Boolean;
	names_dehoist: bool => "names.dehoist", Boolean;
	sticky_roles: List<StickyRoles> => "sticky-roles", Structured;
	reaction_roles: List<ReactionRole> => "reaction-roles", Structured;
	roles_admin: List<RoleId> => "roles.admin", Role;
	roles_initial: Option<RoleId> => "roles.initial", Role;
	roles_initial_humans: Option<RoleId> => "roles.initial-humans", Role;
	roles_initial_bots: Option<RoleId> => "roles.initial-bots", Role;
	roles_moderator: List<RoleId> => "roles.moderator", Role;
	roles_muted: Option<RoleId> => "roles.muted", Role;
	roles_restricted_reaction: Option<RoleId> => "roles.restricted-reaction", Role;
	roles_restricted_embed: Option<RoleId> => "roles.restricted-embed", Role;
	roles_restricted_emoji: Option<RoleId> => "roles.restricted-emoji", Role;
	roles_restricted_attachment: Option<RoleId> => "roles.restricted-attachment", Role;
	roles_restricted_voice: Option<RoleId> => "roles.restricted-voice", Role;
	roles_public: List<RoleId> => "roles.public", Role;
	roles_remove_initial: bool => "roles.remove-initial", Boolean;
	roles_unique_role_sets: List<UniqueRoleSet> => "roles.unique-role-sets", Structured;
	selfmod_attachments_enabled: bool => "selfmod.attachments.enabled", Boolean;
	selfmod_attachments_ignored_roles: List<RoleId> => "selfmod.attachments.ignored-roles", Role;
	selfmod_attachments_ignored_channels: List<ChannelId> => "selfmod.attachments.ignored-channels", TextChannel;
	selfmod_attachments_soft_action: i16 => "selfmod.attachments.soft-action", SoftAction;
	selfmod_attachments_hard_action: i16 => "selfmod.attachments.hard-action", HardAction;
	selfmod_attachments_hard_action_duration: Option<i64> => "selfmod.attachments.hard-action-duration", Duration { maximum: FIVE_YEARS };
	selfmod_attachments_threshold_maximum: i16 = 10 => "selfmod.attachments.threshold-maximum", Integer { minimum: 0, maximum: 100 };
	selfmod_attachments_threshold_duration: i32 = 60000 => "selfmod.attachments.threshold-duration", Duration { maximum: i32::MAX as i64 };
	selfmod_capitals_enabled: bool => "selfmod.capitals.enabled", Boolean;
	selfmod_capitals_ignored_roles: List<RoleId> => "selfmod.capitals.ignored-roles", Role;
	selfmod_capitals_ignored_channels: List<ChannelId> => "selfmod.capitals.ignored-channels", TextChannel;
	selfmod_capitals_minimum: i16 = 15 => "selfmod.capitals.minimum", Integer { minimum: 5, maximum: 2000 };
	selfmod_capitals_maximum: i16 = 50 => "selfmod.capitals.maximum", Integer { minimum: 10, maximum: 100 };
	selfmod_capitals_soft_action: i16 => "selfmod.capitals.soft-action", SoftAction;
	selfmod_capitals_hard_action: i16 => "selfmod.capitals.hard-action", HardAction;
	selfmod_capitals_hard_action_duration: Option<i64> => "selfmod.capitals.hard-action-duration", Duration { maximum: FIVE_YEARS };
	selfmod_capitals_threshold_maximum: i16 = 10 => "selfmod.capitals.threshold-maximum", Integer { minimum: 0, maximum: 100 };
	selfmod_capitals_threshold_duration: i32 = 60000 => "selfmod.capitals.threshold-duration", Duration { maximum: i32::MAX as i64 };
	selfmod_emojis_enabled: bool => "selfmod.emojis.enabled", Boolean;
	selfmod_emojis_ignored_roles: List<RoleId> => "selfmod.emojis.ignored-roles", Role;
	selfmod_emojis_ignored_channels: List<ChannelId> => "selfmod.emojis.ignored-channels", TextChannel;
	selfmod_emojis_maximum: i16 = 20 => "selfmod.emojis.maximum", Integer { minimum: 1, maximum: 100 };
	selfmod_emojis_soft_action: i16 => "selfmod.emojis.soft-action", SoftAction;
	selfmod_emojis_hard_action: i16 => "selfmod.emojis.hard-action", HardAction;
	selfmod_emojis_hard_action_duration: Option<i64> => "selfmod.emojis.hard-action-duration", Duration { maximum: FIVE_YEARS };
	selfmod_emojis_threshold_maximum: i16 = 10 => "selfmod.emojis.threshold-maximum", Integer { minimum: 0, maximum: 100 };
	selfmod_emojis_threshold_duration: i32 = 60000 => "selfmod.emojis.threshold-duration", Duration { maximum: i32::MAX as i64 };
	selfmod_links_enabled: bool => "selfmod.links.enabled", Boolean;
	selfmod_links_allowed: List<Box<str>> => "selfmod.links.allowed", Hostname;
	selfmod_links_ignored_roles: List<RoleId> => "selfmod.links.ignored-roles", Role;
	selfmod_links_ignored_channels: List<ChannelId> => "selfmod.links.ignored-channels", TextChannel;
	selfmod_links_soft_action: i16 => "selfmod.links.soft-action", SoftAction;
	selfmod_links_hard_action: i16 => "selfmod.links.hard-action", HardAction;
	selfmod_links_hard_action_duration: Option<i64> => "selfmod.links.hard-action-duration", Duration { maximum: FIVE_YEARS };
	selfmod_links_threshold_maximum: i16 = 10 => "selfmod.links.threshold-maximum", Integer { minimum: 0, maximum: 100 };
	selfmod_links_threshold_duration: i32 = 60000 => "selfmod.links.threshold-duration", Duration { maximum: i32::MAX as i64 };
	selfmod_messages_enabled: bool => "selfmod.messages.enabled", Boolean;
	selfmod_messages_ignored_roles: List<RoleId> => "selfmod.messages.ignored-roles", Role;
	selfmod_messages_ignored_channels: List<ChannelId> => "selfmod.messages.ignored-channels", TextChannel;
	selfmod_messages_maximum: i16 = 5 => "selfmod.messages.maximum", Integer { minimum: 2, maximum: 100 };
	selfmod_messages_queue_size: i16 = 50 => "selfmod.messages.queue-size", Integer { minimum: 10, maximum: 100 };
	selfmod_messages_soft_action: i16 => "selfmod.messages.soft-action", SoftAction;
	selfmod_messages_hard_action: i16 => "selfmod.messages.hard-action", HardAction;
	selfmod_messages_hard_action_duration: Option<i64> => "selfmod.messages.hard-action-duration", Duration { maximum: FIVE_YEARS };
	selfmod_messages_threshold_maximum: i16 = 10 => "selfmod.messages.threshold-maximum", Integer { minimum: 0, maximum: 100 };
	selfmod_messages_threshold_duration: i32 = 60000 => "selfmod.messages.threshold-duration", Duration { maximum: i32::MAX as i64 };
	selfmod_newlines_enabled: bool => "selfmod.newlines.enabled", Boolean;
	selfmod_newlines_ignored_roles: List<RoleId> => "selfmod.newlines.ignored-roles", Role;
	selfmod_newlines_ignored_channels: List<ChannelId> => "selfmod.newlines.ignored-channels", TextChannel;
	selfmod_newlines_maximum: i16 = 20 => "selfmod.newlines.maximum", Integer { minimum: 10, maximum: 100 };
	selfmod_newlines_soft_action: i16 => "selfmod.newlines.soft-action", SoftAction;
	selfmod_newlines_hard_action: i16 => "selfmod.newlines.hard-action", HardAction;
	selfmod_newlines_hard_action_duration: Option<i64> => "selfmod.newlines.hard-action-duration", Duration { maximum: FIVE_YEARS };
	selfmod_newlines_threshold_maximum: i16 = 10 => "selfmod.newlines.threshold-maximum", Integer { minimum: 0, maximum: 100 };
	selfmod_newlines_threshold_duration: i32 = 60000 => "selfmod.newlines.threshold-duration", Duration { maximum: i32::MAX as i64 };
	selfmod_invites_enabled: bool => "selfmod.invites.enabled", Boolean;
	selfmod_invites_ignored_codes: List<Box<str>> => "selfmod.invites.ignored-codes", InviteCode;
	selfmod_invites_ignored_guilds: List<GuildId> => "selfmod.invites.ignored-guilds", Guild;
	selfmod_invites_ignored_roles: List<RoleId> => "selfmod.invites.ignored-roles", Role;
	selfmod_invites_ignored_channels: List<ChannelId> => "selfmod.invites.ignored-channels", TextChannel;
	selfmod_invites_soft_action: i16 => "selfmod.invites.soft-action", SoftAction;
	selfmod_invites_hard_action: i16 => "selfmod.invites.hard-action", HardAction;
	selfmod_invites_hard_action_duration: Option<i64> => "selfmod.invites.hard-action-duration", Duration { maximum: FIVE_YEARS };
	selfmod_invites_threshold_maximum: i16 = 10 => "selfmod.invites.threshold-maximum", Integer { minimum: 0, maximum: 100 };
	selfmod_invites_threshold_duration: i32 = 60000 => "selfmod.invites.threshold-duration", Duration { maximum: i32::MAX as i64 };
	selfmod_filter_enabled: bool => "selfmod.filter.enabled", Boolean;
	selfmod_filter_raw: List<Box<str>> => "selfmod.filter.raw", Word;
	selfmod_filter_ignored_roles: List<RoleId> => "selfmod.filter.ignored-roles", Role;
	selfmod_filter_ignored_channels: List<ChannelId> => "selfmod.filter.ignored-channels", TextChannel;
	selfmod_filter_soft_action: i16 => "selfmod.filter.soft-action", SoftAction;
	selfmod_filter_hard_action: i16 => "selfmod.filter.hard-action", HardAction;
	selfmod_filter_hard_action_duration: Option<i64> => "selfmod.filter.hard-action-duration", Duration { maximum: FIVE_YEARS };
	selfmod_filter_threshold_maximum: i16 = 10 => "selfmod.filter.threshold-maximum", Integer { minimum: 0, maximum: 100 };
	selfmod_filter_threshold_duration: i32 = 60000 => "selfmod.filter.threshold-duration", Duration { maximum: i32::MAX as i64 };
	selfmod_reactions_enabled: bool => "selfmod.reactions.enabled", Boolean;
	selfmod_reactions_ignored_roles: List<RoleId> => "selfmod.reactions.ignored-roles", Role;
	selfmod_reactions_ignored_channels: List<ChannelId> => "selfmod.reactions.ignored-channels", TextChannel;
	selfmod_reactions_allowed: List<Box<str>> => "selfmod.reactions.allowed", Emoji;
	selfmod_reactions_blocked: List<Box<str>> => "selfmod.reactions.blocked", Emoji;
	selfmod_reactions_soft_action: i16 => "selfmod.reactions.soft-action", SoftAction;
	selfmod_reactions_hard_action: i16 => "selfmod.reactions.hard-action", HardAction;
	selfmod_reactions_hard_action_duration: Option<i64> => "selfmod.reactions.hard-action-duration", Duration { maximum: FIVE_YEARS };
	selfmod_reactions_threshold_maximum: i16 = 10 => "selfmod.reactions.threshold-maximum", Integer { minimum: 0, maximum: 100 };
	selfmod_reactions_threshold_duration: i32 = 60000 => "selfmod.reactions.threshold-duration", Duration { maximum: i32::MAX as i64 };
	selfmod_spoilers_enabled: bool => "selfmod.spoilers.enabled", Boolean;
	selfmod_spoilers_ignored_roles: List<RoleId> => "selfmod.spoilers.ignored-roles", Role;
	selfmod_spoilers_ignored_channels: List<ChannelId> => "selfmod.spoilers.ignored-channels", TextChannel;
	selfmod_spoilers_maximum: i16 = 5 => "selfmod.spoilers.maximum", Integer { minimum: 1, maximum: 100 };
	selfmod_spoilers_soft_action: i16 => "selfmod.spoilers.soft-action", SoftAction;
	selfmod_spoilers_hard_action: i16 => "selfmod.spoilers.hard-action", HardAction;
	selfmod_spoilers_hard_action_duration: Option<i64> => "selfmod.spoilers.hard-action-duration", Duration { maximum: FIVE_YEARS };
	selfmod_spoilers_threshold_maximum: i16 = 10 => "selfmod.spoilers.threshold-maximum", Integer { minimum: 0, maximum: 100 };
	selfmod_spoilers_threshold_duration: i32 = 60000 => "selfmod.spoilers.threshold-duration", Duration { maximum: i32::MAX as i64 };
	selfmod_ignored_channels: List<ChannelId> => "selfmod.ignored-channels", TextChannel;
	no_mention_spam_enabled: bool => "no-mention-spam.enabled", Boolean;
	no_mention_spam_alerts: bool => "no-mention-spam.alerts", Boolean;
	no_mention_spam_mentions_allowed: i16 = 20 => "no-mention-spam.mentions-allowed", Integer { minimum: 0, maximum: 1000 };
	no_mention_spam_time_period: i32 = 8 => "no-mention-spam.time-period", Integer { minimum: 0, maximum: 3600 };
	events_unknown_messages: bool => "events.unknown-messages", Boolean;
	events_include_bots: bool => "events.include-bots", Boolean;
	channels_ignore_voice_activity: List<ChannelId> => "channels.ignore.voice-activity", VoiceChannel;
	events_timeout: bool => "events.timeout", Boolean;
}
