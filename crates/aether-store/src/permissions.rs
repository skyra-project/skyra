use twilight_model::{
	channel::{ChannelType, permission_overwrite::PermissionOverwrite},
	guild::Permissions,
	id::{
		Id,
		marker::{ChannelMarker, RoleMarker, UserMarker},
	},
};
use twilight_util::permission_calculator::PermissionCalculator;

use crate::Guild;

impl Guild {
	/// The guild-wide permissions of a member. The roles come from the caller,
	/// because most events and interactions already carry them.
	pub fn permissions(&self, user: Id<UserMarker>, roles: &[Id<RoleMarker>]) -> Permissions {
		let roles = self.role_permissions(roles);
		self.calculator(user, &roles).root()
	}

	/// The permissions of a member in a channel or thread, or `None` when the
	/// channel is not known.
	pub fn permissions_in(
		&self,
		user: Id<UserMarker>,
		roles: &[Id<RoleMarker>],
		channel: Id<ChannelMarker>,
	) -> Option<Permissions> {
		let channel = self.permission_channel(channel)?;
		Some(self.permissions_with(user, roles, &channel.permission_overwrites))
	}

	/// The permissions of a member in a channel that was read from Discord.
	pub fn permissions_with(
		&self,
		user: Id<UserMarker>,
		roles: &[Id<RoleMarker>],
		overwrites: &[PermissionOverwrite],
	) -> Permissions {
		let roles = self.role_permissions(roles);
		// For the actual kind, twilight would leave out what the chats of voice
		// channels need. It leaves out nothing for this one.
		self.calculator(user, &roles).in_channel(ChannelType::GuildCategory, overwrites)
	}

	fn role_permissions(&self, roles: &[Id<RoleMarker>]) -> Vec<(Id<RoleMarker>, Permissions)> {
		roles.iter().filter_map(|id| Some((*id, self.roles.get(id)?.permissions))).collect()
	}

	fn calculator<'a>(
		&self,
		user: Id<UserMarker>,
		roles: &'a [(Id<RoleMarker>, Permissions)],
	) -> PermissionCalculator<'a> {
		// The @everyone role has the guild's ID.
		let everyone = self.roles.get(&self.id.cast()).map_or(Permissions::empty(), |role| role.permissions);
		PermissionCalculator::new(self.id, user, everyone, roles).owner_id(self.meta.owner_id)
	}
}
