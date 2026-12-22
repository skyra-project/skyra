use serde_json::{Value, json};
use twilight_model::id::{
	Id,
	marker::{ChannelMarker, RoleMarker, UserMarker},
};

use super::{GuildSettings, InvalidValue, KEYS, Key, Kind, List, Problem, ReplacedRole, StickyRoles};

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
			"selfmodEmojisHardAction", "selfmodEmojisHardActionDuration" => selfmod_emojis_hard_action, selfmod_emojis_hard_action_duration;
			"selfmodFilterHardAction", "selfmodFilterHardActionDuration" => selfmod_filter_hard_action, selfmod_filter_hard_action_duration;
			"selfmodInvitesHardAction", "selfmodInvitesHardActionDuration" => selfmod_invites_hard_action, selfmod_invites_hard_action_duration;
			"selfmodLinksHardAction", "selfmodLinksHardActionDuration" => selfmod_links_hard_action, selfmod_links_hard_action_duration;
			"selfmodMessagesHardAction", "selfmodMessagesHardActionDuration" => selfmod_messages_hard_action, selfmod_messages_hard_action_duration;
			"selfmodNewlinesHardAction", "selfmodNewlinesHardActionDuration" => selfmod_newlines_hard_action, selfmod_newlines_hard_action_duration;
			"selfmodReactionsHardAction", "selfmodReactionsHardActionDuration" => selfmod_reactions_hard_action, selfmod_reactions_hard_action_duration;
			"selfmodSpoilersHardAction", "selfmodSpoilersHardActionDuration" => selfmod_spoilers_hard_action, selfmod_spoilers_hard_action_duration;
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

	/// Changes whether a user gets a role when they join again. Returns `false`
	/// when it was already so.
	pub fn set_sticky(&mut self, user: Id<UserMarker>, role: Id<RoleMarker>, is_sticky: bool) -> bool {
		let entry = self.sticky_roles.iter().find(|entry| entry.user == user).cloned();
		let empty = || StickyRoles { user, roles: List::default(), replaced: List::default() };
		let mut entry = entry.unwrap_or_else(empty);
		let is_changed = if is_sticky { entry.roles.add(role) } else { entry.roles.retain(|other| *other != role) };
		let is_forgotten = !is_sticky && entry.replaced.retain(|replaced| replaced.from != role && replaced.to != role);
		if is_changed || is_forgotten {
			self.save_sticky(entry);
		}
		is_changed
	}

	/// Changes the role of a restriction for those who get it back. Until
	/// [`forget_replaced`](Self::forget_replaced), they may still have the
	/// previous one.
	pub fn replace_sticky(&mut self, from: Id<RoleMarker>, to: Id<RoleMarker>) {
		let entries = self.sticky_roles.iter().filter(|entry| entry.roles.contains(&from)).cloned().collect::<Vec<_>>();
		for mut entry in entries {
			entry.roles = entry.roles.iter().map(|role| if *role == from { to } else { *role }).collect();
			// They may have an even older one.
			let older =
				entry.replaced.iter().map(|old| if old.to == from { ReplacedRole { to, ..*old } } else { *old });
			entry.replaced = older.chain([ReplacedRole { from, to }]).filter(|old| old.from != old.to).collect();
			self.save_sticky(entry);
		}
	}

	/// The previous roles of a restriction that a user may still have.
	pub fn replaced(&self, user: Id<UserMarker>, role: Id<RoleMarker>) -> Vec<Id<RoleMarker>> {
		let Some(entry) = self.sticky_roles.iter().find(|entry| entry.user == user) else { return Vec::new() };
		// They may have got it again for something else.
		let replaced = entry.replaced.iter().filter(|old| old.to == role && !entry.roles.contains(&old.from));
		replaced.map(|old| old.from).collect()
	}

	/// The user no longer has the roles that this one replaced.
	pub fn forget_replaced(&mut self, user: Id<UserMarker>, role: Id<RoleMarker>) {
		let entry = self.sticky_roles.iter().find(|entry| entry.user == user).cloned();
		if let Some(mut entry) = entry
			&& entry.replaced.retain(|old| old.to != role)
		{
			self.save_sticky(entry);
		}
	}

	fn save_sticky(&mut self, entry: StickyRoles) {
		self.sticky_roles.retain(|other| other.user != entry.user);
		if !entry.roles.is_empty() {
			self.sticky_roles.add(entry);
		}
	}

	/// Turns off the logs in a channel that no longer exists.
	pub fn forget_log_channel(&mut self, channel: Id<ChannelMarker>) {
		let id = json!(channel);
		let values = serde_json::to_value(&*self).expect("settings are JSON");
		let is_log = |key: &&Key| key.name.starts_with("channels.logs.") && values[&key.property] == id;
		for key in KEYS.iter().filter(is_log) {
			self.set(key, Value::Null).expect("a log can be off");
		}
	}

	/// Removes a role that no longer exists from every setting.
	pub fn forget_role(&mut self, role: Id<RoleMarker>) {
		let id = json!(role);
		let mut values = serde_json::to_value(&*self).expect("settings are JSON");
		for key in KEYS.iter().filter(|key| key.kind == Kind::Role) {
			let value = match &mut values[&key.property] {
				Value::Array(roles) if roles.contains(&id) => {
					roles.retain(|other| *other != id);
					Value::Array(std::mem::take(roles))
				}
				value if *value == id => Value::Null,
				_ => continue,
			};
			self.set(key, value).expect("it was valid with the role");
		}
		self.reaction_roles.retain(|entry| entry.role != role);
		let users = self.sticky_roles.iter().filter(|entry| {
			entry.roles.contains(&role) || entry.replaced.iter().any(|old| old.from == role || old.to == role)
		});
		let users = users.map(|entry| entry.user);
		for user in users.collect::<Vec<_>>() {
			self.set_sticky(user, role, false);
		}
		let sets = self.roles_unique_role_sets.iter().cloned().map(|mut set| {
			set.roles.retain(|other| *other != role);
			set
		});
		self.roles_unique_role_sets = sets.filter(|set| !set.roles.is_empty()).collect();
	}
}
