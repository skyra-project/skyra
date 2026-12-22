use serde_json::Value;

use super::{GuildSettings, InvalidValue, Key, Problem};

/// The automod punishments that are timeouts, whose duration has to be chosen.
const MUTE: i16 = 3;
const TIMEOUT: i16 = 6;

macro_rules! punishments {
	($settings:ident: $($action:literal, $duration:literal => $action_field:ident, $duration_field:ident;)*) => {
		[$(($action, $duration, $settings.$action_field, $settings.$duration_field)),*]
	};
}

impl GuildSettings {
	/// Sets several values that a user changes at once, or returns everything
	/// that is wrong with them. On an error, some may already be set.
	pub fn change(&mut self, changes: Vec<(&'static Key, Value)>) -> Result<(), Vec<InvalidValue>> {
		let changed = changes.iter().map(|(key, _)| &*key.property).collect::<Vec<_>>();
		let mut errors = changes.into_iter().filter_map(|(key, value)| self.set(key, value).err()).collect::<Vec<_>>();

		let punishments = punishments! { self:
			"selfmodAttachmentsHardAction", "selfmodAttachmentsHardActionDuration" => selfmod_attachments_hard_action, selfmod_attachments_hard_action_duration;
			"selfmodCapitalsHardAction", "selfmodCapitalsHardActionDuration" => selfmod_capitals_hard_action, selfmod_capitals_hard_action_duration;
			"selfmodFilterHardAction", "selfmodFilterHardActionDuration" => selfmod_filter_hard_action, selfmod_filter_hard_action_duration;
			"selfmodInvitesHardAction", "selfmodInvitesHardActionDuration" => selfmod_invites_hard_action, selfmod_invites_hard_action_duration;
			"selfmodLinksHardAction", "selfmodLinksHardActionDuration" => selfmod_links_hard_action, selfmod_links_hard_action_duration;
			"selfmodMessagesHardAction", "selfmodMessagesHardActionDuration" => selfmod_messages_hard_action, selfmod_messages_hard_action_duration;
			"selfmodNewlinesHardAction", "selfmodNewlinesHardActionDuration" => selfmod_newlines_hard_action, selfmod_newlines_hard_action_duration;
			"selfmodReactionsHardAction", "selfmodReactionsHardActionDuration" => selfmod_reactions_hard_action, selfmod_reactions_hard_action_duration;
		};
		for (action_key, duration_key, action, duration) in punishments {
			// Older settings may lack a duration, which must not block other changes.
			let is_changed = changed.contains(&action_key) || changed.contains(&duration_key);
			let is_wrong = errors.iter().any(|error| [action_key, duration_key].contains(&&*error.key.property));
			let problem = Problem::TimeoutDuration { value: duration };
			if is_changed
				&& !is_wrong
				&& matches!(action, MUTE | TIMEOUT)
				&& !Problem::TIMEOUT.contains(&duration.unwrap_or(0))
			{
				errors.push(InvalidValue { key: Key::by_property(duration_key).expect("the table has it"), problem });
			}
		}
		if errors.is_empty() { Ok(()) } else { Err(errors) }
	}
}
