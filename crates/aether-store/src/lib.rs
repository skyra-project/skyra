//! What Aether remembers about Discord, organised per guild.
//!
//! Guild metadata, roles, channels and emojis are kept for every guild, because
//! permission checks and the API need them. Members, usernames, voice states and
//! messages are personal data, so they are kept only where a feature reads them.
//! See [`Retention`].
//!
//! [`Store::apply`] updates the store from a gateway event and returns the
//! value the event replaced, so logs never look up a "before" that has already
//! changed.

mod guild;
mod member;
mod message;
mod models;
mod permissions;
mod store;

pub use guild::Guild;
pub use member::{Member, Members};
pub use message::{Attachment, Author, Message, Messages, Origin};
pub use models::{Channel, Emoji, GuildMeta, Role, VoiceState, VoiceStates};
pub use store::{Before, Retention, Store};
