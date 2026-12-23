//! Who counts as a moderator or an administrator of a guild.

use aether_db::GuildSettings;
use aether_store::Guild;
use twilight_model::{
	guild::Permissions,
	id::{
		Id,
		marker::{RoleMarker, UserMarker},
	},
};

/// Automod leaves moderators alone.
pub fn is_moderator(guild: &Guild, settings: &GuildSettings, user: Id<UserMarker>, roles: &[Id<RoleMarker>]) -> bool {
	is_manager(guild, settings, user, roles)
		|| holds(guild, &settings.roles_moderator, Permissions::BAN_MEMBERS, user, roles)
}

/// Who may change the settings.
pub fn is_manager(guild: &Guild, settings: &GuildSettings, user: Id<UserMarker>, roles: &[Id<RoleMarker>]) -> bool {
	guild.meta.owner_id == user || holds(guild, &settings.roles_admin, Permissions::MANAGE_GUILD, user, roles)
}

/// The configured roles decide, or the permission when there are none.
fn holds(
	guild: &Guild,
	configured: &[Id<RoleMarker>],
	permission: Permissions,
	user: Id<UserMarker>,
	roles: &[Id<RoleMarker>],
) -> bool {
	if configured.is_empty() {
		guild.permissions(user, roles).contains(permission)
	} else {
		roles.iter().any(|role| configured.contains(role))
	}
}
