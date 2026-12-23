use aether_db::GuildSettings;
use twilight_model::id::{
	Id,
	marker::{ChannelMarker, RoleMarker},
};

use crate::{Filter, Punishment, SoftAction, Source};

/// The filters that have a [`Rule`] and read messages.
pub const MESSAGE_FILTERS: [Filter; 9] = [
	Filter::Attachments,
	Filter::Capitals,
	Filter::Emojis,
	Filter::Invites,
	Filter::Links,
	Filter::Messages,
	Filter::Newlines,
	Filter::Spoilers,
	Filter::Words,
];

/// The settings that every filter has.
#[derive(Clone, Copy)]
pub struct Rule<'a> {
	pub enabled: bool,
	ignored_roles: &'a [Id<RoleMarker>],
	ignored_channels: &'a [Id<ChannelMarker>],
	soft_action: i16,
	hard_action: i16,
	hard_action_duration: Option<i64>,
	threshold_maximum: i16,
	threshold_duration: i32,
}

macro_rules! rule {
	($settings:ident, $enabled:ident, $roles:ident, $channels:ident, $soft:ident, $hard:ident, $duration:ident, $maximum:ident, $period:ident) => {
		Rule {
			enabled: $settings.$enabled,
			ignored_roles: &$settings.$roles,
			ignored_channels: &$settings.$channels,
			soft_action: $settings.$soft,
			hard_action: $settings.$hard,
			hard_action_duration: $settings.$duration,
			threshold_maximum: $settings.$maximum,
			threshold_duration: $settings.$period,
		}
	};
}

impl<'a> Rule<'a> {
	/// The rule of any filter but [`Filter::Mentions`], which has settings of its
	/// own.
	pub fn of(settings: &'a GuildSettings, filter: Filter) -> Self {
		match filter {
			Filter::Attachments => rule!(
				settings,
				selfmod_attachments_enabled,
				selfmod_attachments_ignored_roles,
				selfmod_attachments_ignored_channels,
				selfmod_attachments_soft_action,
				selfmod_attachments_hard_action,
				selfmod_attachments_hard_action_duration,
				selfmod_attachments_threshold_maximum,
				selfmod_attachments_threshold_duration
			),
			Filter::Capitals => rule!(
				settings,
				selfmod_capitals_enabled,
				selfmod_capitals_ignored_roles,
				selfmod_capitals_ignored_channels,
				selfmod_capitals_soft_action,
				selfmod_capitals_hard_action,
				selfmod_capitals_hard_action_duration,
				selfmod_capitals_threshold_maximum,
				selfmod_capitals_threshold_duration
			),
			Filter::Emojis => rule!(
				settings,
				selfmod_emojis_enabled,
				selfmod_emojis_ignored_roles,
				selfmod_emojis_ignored_channels,
				selfmod_emojis_soft_action,
				selfmod_emojis_hard_action,
				selfmod_emojis_hard_action_duration,
				selfmod_emojis_threshold_maximum,
				selfmod_emojis_threshold_duration
			),
			Filter::Invites => rule!(
				settings,
				selfmod_invites_enabled,
				selfmod_invites_ignored_roles,
				selfmod_invites_ignored_channels,
				selfmod_invites_soft_action,
				selfmod_invites_hard_action,
				selfmod_invites_hard_action_duration,
				selfmod_invites_threshold_maximum,
				selfmod_invites_threshold_duration
			),
			Filter::Links => rule!(
				settings,
				selfmod_links_enabled,
				selfmod_links_ignored_roles,
				selfmod_links_ignored_channels,
				selfmod_links_soft_action,
				selfmod_links_hard_action,
				selfmod_links_hard_action_duration,
				selfmod_links_threshold_maximum,
				selfmod_links_threshold_duration
			),
			Filter::Messages => rule!(
				settings,
				selfmod_messages_enabled,
				selfmod_messages_ignored_roles,
				selfmod_messages_ignored_channels,
				selfmod_messages_soft_action,
				selfmod_messages_hard_action,
				selfmod_messages_hard_action_duration,
				selfmod_messages_threshold_maximum,
				selfmod_messages_threshold_duration
			),
			Filter::Newlines => rule!(
				settings,
				selfmod_newlines_enabled,
				selfmod_newlines_ignored_roles,
				selfmod_newlines_ignored_channels,
				selfmod_newlines_soft_action,
				selfmod_newlines_hard_action,
				selfmod_newlines_hard_action_duration,
				selfmod_newlines_threshold_maximum,
				selfmod_newlines_threshold_duration
			),
			Filter::Reactions => rule!(
				settings,
				selfmod_reactions_enabled,
				selfmod_reactions_ignored_roles,
				selfmod_reactions_ignored_channels,
				selfmod_reactions_soft_action,
				selfmod_reactions_hard_action,
				selfmod_reactions_hard_action_duration,
				selfmod_reactions_threshold_maximum,
				selfmod_reactions_threshold_duration
			),
			Filter::Spoilers => rule!(
				settings,
				selfmod_spoilers_enabled,
				selfmod_spoilers_ignored_roles,
				selfmod_spoilers_ignored_channels,
				selfmod_spoilers_soft_action,
				selfmod_spoilers_hard_action,
				selfmod_spoilers_hard_action_duration,
				selfmod_spoilers_threshold_maximum,
				selfmod_spoilers_threshold_duration
			),
			Filter::Words => rule!(
				settings,
				selfmod_filter_enabled,
				selfmod_filter_ignored_roles,
				selfmod_filter_ignored_channels,
				selfmod_filter_soft_action,
				selfmod_filter_hard_action,
				selfmod_filter_hard_action_duration,
				selfmod_filter_threshold_maximum,
				selfmod_filter_threshold_duration
			),
			Filter::Mentions => unreachable!("mention spam has no rule"),
		}
	}

	pub fn applies(&self, settings: &GuildSettings, source: &Source) -> bool {
		self.enabled
			&& !settings.selfmod_ignored_channels.contains(&source.channel)
			&& !self.ignored_channels.contains(&source.channel)
			&& !self.ignored_roles.iter().any(|role| source.roles.contains(role))
	}

	pub fn soft_action(&self) -> SoftAction {
		SoftAction::from_bits_truncate(self.soft_action as u8)
	}

	pub fn punishment(&self) -> Option<(Punishment, Option<i64>)> {
		let duration = self.hard_action_duration.filter(|duration| *duration > 0);
		let punishment = match self.hard_action {
			1 => Punishment::Warning,
			2 => Punishment::Kick,
			3 => Punishment::Mute,
			4 => Punishment::Softban,
			5 => Punishment::Ban,
			// Discord has no permanent timeouts.
			6 if duration.is_some() => Punishment::Timeout,
			_ => return None,
		};
		let has_duration = !matches!(punishment, Punishment::Kick | Punishment::Softban);
		Some((punishment, duration.filter(|_| has_duration)))
	}

	/// The points that lead to the punishment, and the milliseconds each one
	/// lasts. `None` punishes every match.
	pub fn threshold(&self) -> Option<(u32, u64)> {
		let maximum = u32::try_from(self.threshold_maximum).ok()?;
		let duration = u64::try_from(self.threshold_duration).ok()?;
		(maximum > 0 && duration > 0).then_some((maximum, duration))
	}
}
