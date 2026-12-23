//! The settings of a guild: one row of `guilds`, one field per column.

mod change;
mod field;
mod key;
mod store;
mod table;

pub use field::{List, ReactionRole, ReplacedRole, StickyRoles, UniqueRoleSet};
pub use key::{InvalidValue, Key, Kind, Problem, RoleRefusal};
pub use store::{Edit, SettingsStore};
pub use table::{GuildSettings, KEYS};
