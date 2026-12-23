use std::{
	collections::BTreeMap,
	time::{Duration, SystemTime, UNIX_EPOCH},
};

use compact_str::CompactString;
use twilight_model::{
	channel::Message as ModelMessage,
	id::{
		Id,
		marker::{ChannelMarker, MessageMarker, UserMarker},
	},
	util::ImageHash,
};

const DISCORD_EPOCH: Duration = Duration::from_millis(1_420_070_400_000);

#[derive(Clone, Debug, PartialEq)]
pub struct Author {
	pub id: Id<UserMarker>,
	pub name: CompactString,
	pub discriminator: u16,
	pub avatar: Option<ImageHash>,
	pub bot: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
	pub content_type: Option<CompactString>,
	pub height: Option<u64>,
	pub proxy_url: Box<str>,
	pub url: Box<str>,
	pub width: Option<u64>,
}

/// What decides where something in a channel may be logged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Origin {
	pub nsfw: bool,
	pub parent_id: Option<Id<ChannelMarker>>,
}

/// What the message logs show.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
	pub attachments: Box<[Attachment]>,
	pub author: Author,
	pub channel_id: Id<ChannelMarker>,
	pub content: Box<str>,
	pub embed_images: Box<[Box<str>]>,
	/// The first description or field value of the embeds, shown when the
	/// message has no content.
	pub embed_text: Option<Box<str>>,
	/// Kept with the message, because a thread is forgotten when it is archived.
	pub origin: Option<Origin>,
	pub webhook: bool,
}

impl From<&ModelMessage> for Message {
	fn from(message: &ModelMessage) -> Self {
		let embed_text = message
			.embeds
			.iter()
			.find_map(|embed| embed.description.as_deref().or(embed.fields.first().map(|field| field.value.as_str())));
		Self {
			attachments: message
				.attachments
				.iter()
				.map(|attachment| Attachment {
					content_type: attachment.content_type.as_deref().map(Into::into),
					height: attachment.height,
					proxy_url: attachment.proxy_url.as_str().into(),
					url: attachment.url.as_str().into(),
					width: attachment.width,
				})
				.collect(),
			author: Author {
				id: message.author.id,
				name: message.author.name.as_str().into(),
				discriminator: message.author.discriminator,
				avatar: message.author.avatar,
				bot: message.author.bot,
			},
			channel_id: message.channel_id,
			content: message.content.as_str().into(),
			embed_images: message
				.embeds
				.iter()
				.filter_map(|embed| embed.image.as_ref().map(|image| image.url.as_str().into()))
				.collect(),
			embed_text: embed_text.map(Into::into),
			origin: None,
			webhook: message.webhook_id.is_some(),
		}
	}
}

/// The recent messages of a guild. A message ID holds its creation time, so
/// ordering by ID is ordering by age.
#[derive(Debug, Default)]
pub struct Messages(BTreeMap<Id<MessageMarker>, Message>);

impl Messages {
	pub const LIFETIME: Duration = Duration::from_mins(15);

	pub fn get(&self, id: Id<MessageMarker>) -> Option<&Message> {
		self.0.get(&id)
	}

	pub fn len(&self) -> usize {
		self.0.len()
	}

	pub fn is_empty(&self) -> bool {
		self.0.is_empty()
	}

	pub(crate) fn insert(&mut self, id: Id<MessageMarker>, message: Message) {
		self.0.insert(id, message);
	}

	/// An edit of a message that is not kept is not added: it may be years old.
	pub(crate) fn edit(&mut self, id: Id<MessageMarker>, message: impl FnOnce() -> Message) -> Option<Message> {
		self.0.get_mut(&id).map(|previous| {
			let next = Message { origin: previous.origin, ..message() };
			std::mem::replace(previous, next)
		})
	}

	pub(crate) fn remove(&mut self, id: Id<MessageMarker>) -> Option<Message> {
		self.0.remove(&id)
	}

	pub(crate) fn sweep(&mut self, now: SystemTime) {
		let age = now.duration_since(UNIX_EPOCH + DISCORD_EPOCH + Self::LIFETIME).unwrap_or_default();
		if let Some(oldest_kept) = u64::try_from(age.as_millis()).ok().and_then(|age| Id::new_checked(age << 22)) {
			self.0 = self.0.split_off(&oldest_kept);
		}
	}
}
