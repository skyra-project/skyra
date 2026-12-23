//! What Skyra does to a user, by a command or by herself: the action, the
//! direct message, the case and the moderation log.

use std::{
	collections::{BTreeMap, BTreeSet, HashMap, HashSet},
	hash::Hash,
	pin::Pin,
	sync::Arc,
	task::{self, Poll, Waker},
	time::Duration as StdDuration,
};

use aether_db::{
	Case, CaseError, CaseFilter, CaseFlags, CaseKind, Completes, GuildSettings, MAXIMUM_TIMEOUT, NewCase,
	UnfinishedAction, UnfinishedCase,
};
use parking_lot::Mutex;
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime};
use tokio::{sync::OwnedMutexGuard, time::sleep};
use twilight_http::{api_error::ApiError, error::ErrorType, request::AuditLogReason};
use twilight_model::{
	channel::message::MessageFlags,
	guild::{Member, Permissions, audit_log::AuditLogEventType},
	http::attachment::Attachment,
	id::{
		Id,
		marker::{ChannelMarker, GuildMarker, MessageMarker, RoleMarker, UserMarker},
	},
	util::Timestamp,
};

use crate::{
	bot::Bot,
	render::moderation::{self as render, Notice},
};

type GuildId = Id<GuildMarker>;
type RoleId = Id<RoleMarker>;
type UserId = Id<UserMarker>;

/// How long after a removal Skyra does not remove the same user again by
/// herself. She often checks several messages of a member at once.
const RECENT: Duration = Duration::seconds(10);

/// Marks a case that lifted something while the user was away.
const AWAY: &str = "away";

/// When Discord ends the timeout of a case.
pub const TIMES: &str = "until";

/// The nickname that a case set. Older cases lack it.
const NEW_NAME: &str = "newName";

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Action {
	Ban {
		delete_messages: Duration,
	},
	/// A ban and an unban, to delete messages.
	Softban {
		delete_messages: Duration,
	},
	Kick,
	Timeout,
	Warning,
	/// Only ever lifted. New ones are timeouts.
	Mute,
	VoiceMute,
	VoiceKick,
	/// The nickname to set, which for a lift is the one before.
	Nickname(Option<String>),
	RoleAdd(RoleId),
	RoleRemove(RoleId),
	Restriction(Restriction),
}

/// An image that a moderator attached.
#[derive(Clone, Debug)]
pub struct Evidence {
	pub url: String,
	/// The name to upload it with, which says what kind of image it is.
	pub filename: &'static str,
}

/// Something a role takes from members, by its permissions in the channels.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Restriction {
	Attachment,
	Embed,
	Emoji,
	Reaction,
	Voice,
}

impl Restriction {
	pub const ALL: [Self; 5] = [Self::Attachment, Self::Embed, Self::Emoji, Self::Reaction, Self::Voice];

	pub fn role(self, settings: &GuildSettings) -> Option<RoleId> {
		match self {
			Self::Attachment => settings.roles_restricted_attachment,
			Self::Embed => settings.roles_restricted_embed,
			Self::Emoji => settings.roles_restricted_emoji,
			Self::Reaction => settings.roles_restricted_reaction,
			Self::Voice => settings.roles_restricted_voice,
		}
	}

	pub fn role_mut(self, settings: &mut GuildSettings) -> &mut Option<RoleId> {
		match self {
			Self::Attachment => &mut settings.roles_restricted_attachment,
			Self::Embed => &mut settings.roles_restricted_embed,
			Self::Emoji => &mut settings.roles_restricted_emoji,
			Self::Reaction => &mut settings.roles_restricted_reaction,
			Self::Voice => &mut settings.roles_restricted_voice,
		}
	}

	pub fn role_name(self) -> &'static str {
		match self {
			Self::Attachment => "Attachment Restricted",
			Self::Embed => "Embed Restricted",
			Self::Emoji => "Emoji Restricted",
			Self::Reaction => "Reaction Restricted",
			Self::Voice => "Voice Restricted",
		}
	}

	/// What its role may not do in channels with messages, and in those with
	/// voice.
	pub fn denies(self) -> (Permissions, Permissions) {
		let none = Permissions::empty();
		match self {
			Self::Attachment => (Permissions::ATTACH_FILES, none),
			Self::Embed => (Permissions::EMBED_LINKS, none),
			Self::Emoji => (Permissions::USE_EXTERNAL_EMOJIS | Permissions::USE_EXTERNAL_STICKERS, none),
			Self::Reaction => (Permissions::ADD_REACTIONS, none),
			Self::Voice => (none, Permissions::CONNECT),
		}
	}
}

impl Action {
	/// The action of a case, from what [`Bot::remembered`] saved.
	pub fn of(kind: CaseKind, lift: bool, extra_data: Option<&Value>) -> Option<Self> {
		let text = |key| extra_data?.get(key)?.as_str();
		let role = || text("role")?.parse().ok();
		Some(match kind {
			CaseKind::Ban => Self::Ban { delete_messages: Duration::ZERO },
			CaseKind::Softban => Self::Softban { delete_messages: Duration::ZERO },
			CaseKind::Kick => Self::Kick,
			CaseKind::Timeout => Self::Timeout,
			CaseKind::Warning => Self::Warning,
			CaseKind::Note => return None,
			CaseKind::Mute => Self::Mute,
			CaseKind::VoiceMute => Self::VoiceMute,
			CaseKind::VoiceKick => Self::VoiceKick,
			CaseKind::SetNickname => {
				Self::Nickname(text(if lift { "oldName" } else { NEW_NAME }).map(ToOwned::to_owned))
			}
			CaseKind::RoleAdd => Self::RoleAdd(role()?),
			CaseKind::RoleRemove => Self::RoleRemove(role()?),
			CaseKind::RestrictedAttachment => Self::Restriction(Restriction::Attachment),
			CaseKind::RestrictedEmbed => Self::Restriction(Restriction::Embed),
			CaseKind::RestrictedEmoji => Self::Restriction(Restriction::Emoji),
			CaseKind::RestrictedReaction => Self::Restriction(Restriction::Reaction),
			CaseKind::RestrictedVoice => Self::Restriction(Restriction::Voice),
		})
	}

	pub fn kind(&self) -> CaseKind {
		match self {
			Self::Ban { .. } => CaseKind::Ban,
			Self::Softban { .. } => CaseKind::Softban,
			Self::Kick => CaseKind::Kick,
			Self::Timeout => CaseKind::Timeout,
			Self::Warning => CaseKind::Warning,
			Self::Mute => CaseKind::Mute,
			Self::VoiceMute => CaseKind::VoiceMute,
			Self::VoiceKick => CaseKind::VoiceKick,
			Self::Nickname(_) => CaseKind::SetNickname,
			Self::RoleAdd(_) => CaseKind::RoleAdd,
			Self::RoleRemove(_) => CaseKind::RoleRemove,
			Self::Restriction(Restriction::Attachment) => CaseKind::RestrictedAttachment,
			Self::Restriction(Restriction::Embed) => CaseKind::RestrictedEmbed,
			Self::Restriction(Restriction::Emoji) => CaseKind::RestrictedEmoji,
			Self::Restriction(Restriction::Reaction) => CaseKind::RestrictedReaction,
			Self::Restriction(Restriction::Voice) => CaseKind::RestrictedVoice,
		}
	}

	/// The permission that Skyra needs.
	fn permission(&self) -> Permissions {
		match self {
			Self::Ban { .. } | Self::Softban { .. } => Permissions::BAN_MEMBERS,
			Self::Kick => Permissions::KICK_MEMBERS,
			Self::Timeout => Permissions::MODERATE_MEMBERS,
			Self::Warning => Permissions::empty(),
			Self::VoiceMute => Permissions::MUTE_MEMBERS,
			Self::VoiceKick => Permissions::MOVE_MEMBERS,
			Self::Nickname(_) => Permissions::MANAGE_NICKNAMES,
			Self::Mute | Self::RoleAdd(_) | Self::RoleRemove(_) | Self::Restriction(_) => Permissions::MANAGE_ROLES,
		}
	}

	/// Whether the user is gone afterwards, so a direct message has to go first.
	fn removes(&self) -> bool {
		matches!(self, Self::Ban { .. } | Self::Softban { .. } | Self::Kick)
	}

	/// The open cases that end with this one.
	fn completes(&self) -> Option<Completes<'static>> {
		let (kinds, role): (&[CaseKind], _) = match self {
			Self::Ban { .. } | Self::Softban { .. } => (&[CaseKind::Ban], None),
			Self::Timeout => (&[CaseKind::Timeout], None),
			Self::Mute => (&[CaseKind::Mute], None),
			Self::VoiceMute => (&[CaseKind::VoiceMute], None),
			Self::Nickname(_) => (&[CaseKind::SetNickname], None),
			Self::RoleAdd(role) => (&[CaseKind::RoleAdd], Some(*role)),
			Self::RoleRemove(role) => (&[CaseKind::RoleRemove], Some(*role)),
			Self::Restriction(Restriction::Attachment) => (&[CaseKind::RestrictedAttachment], None),
			Self::Restriction(Restriction::Embed) => (&[CaseKind::RestrictedEmbed], None),
			Self::Restriction(Restriction::Emoji) => (&[CaseKind::RestrictedEmoji], None),
			Self::Restriction(Restriction::Reaction) => (&[CaseKind::RestrictedReaction], None),
			Self::Restriction(Restriction::Voice) => (&[CaseKind::RestrictedVoice], None),
			// A user can have several warnings, each with its own end.
			Self::Kick | Self::VoiceKick | Self::Warning => return None,
		};
		Some(Completes { kinds, role })
	}
}

#[derive(Clone, Debug)]
pub struct Request {
	pub guild: GuildId,
	pub user: UserId,
	/// Looked up when it is not known.
	pub username: Option<String>,
	/// `None` when Skyra acts by herself.
	pub moderator: Option<UserId>,
	pub action: Action,
	/// Whether to end the action instead of applying it.
	pub lift: bool,
	/// The case whose time is over.
	pub ends: Option<i32>,
	/// A timeout needs one.
	pub duration: Option<Duration>,
	pub reason: Option<String>,
	/// It is only kept in the moderation log.
	pub evidence: Option<Evidence>,
	pub message: DirectMessage,
}

/// What the user is told. Users who turned the messages off get none.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DirectMessage {
	#[default]
	None,
	Anonymous,
	/// Names the moderator.
	Signed,
}

#[derive(Clone, Debug)]
pub struct Outcome {
	pub case: Case,
	/// Whether the direct message arrived. `None` when there was none to send.
	pub notified: Option<bool>,
	/// Whether there was an image that the moderation log does not have.
	pub is_image_lost: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ModerationError {
	#[error("the action is already active")]
	AlreadyActive,
	#[error("the action is not active")]
	NotActive,
	#[error("the user is not in the guild")]
	NotMember,
	#[error("the user is not in a voice channel")]
	NotInVoice,
	#[error("Skyra lacks the permission {0:?}")]
	MissingPermission(Permissions),
	#[error("Discord does not let Skyra do it")]
	Forbidden,
	#[error("the action's role is not configured or does not exist")]
	RoleNotConfigured,
	#[error("the role belongs to an integration")]
	RoleManaged,
	#[error("the role is not below Skyra's")]
	RoleAbove,
	#[error("the action needs a duration")]
	NoDuration,
	#[error("the case does not end yet")]
	NotDue,
	#[error("Discord does not say whether it happened")]
	Unclear(#[source] twilight_http::Error),
	/// It is saved later.
	#[error("it is done, but the case could not be saved")]
	NotRecorded(#[source] aether_db::Error),
	#[error(transparent)]
	Database(#[from] aether_db::Error),
	#[error("Discord's answer could not be read")]
	Unreadable(#[from] twilight_http::response::DeserializeBodyError),
	#[error(transparent)]
	Discord(twilight_http::Error),
}

impl ModerationError {
	/// Whether it can go away without anyone changing something.
	pub fn is_outage(&self) -> bool {
		match self {
			Self::NotRecorded(_) | Self::Database(_) | Self::Unreadable(_) | Self::Unclear(_) => true,
			Self::Discord(error) => !is_refusal(error),
			_ => false,
		}
	}
}

/// Whether Discord answered that it did nothing. After a timeout or an error on
/// its side, it may have done it anyway.
pub fn is_refusal(error: &twilight_http::Error) -> bool {
	matches!(error.kind(), ErrorType::Response { status, .. } if status.get() / 100 == 4)
}

type Result<T, E = ModerationError> = std::result::Result<T, E>;

impl From<twilight_http::Error> for ModerationError {
	fn from(error: twilight_http::Error) -> Self {
		match error_code(&error) {
			Some(10_007 | 10_013) => Self::NotMember,
			Some(10_011) => Self::RoleNotConfigured,
			Some(10_026) => Self::NotActive,
			Some(40_032) => Self::NotInVoice,
			Some(50_001 | 50_013) => Self::Forbidden,
			_ => Self::Discord(error),
		}
	}
}

/// Discord's code for what went wrong.
pub fn error_code(error: &twilight_http::Error) -> Option<u64> {
	match error.kind() {
		ErrorType::Response { error: ApiError::General(error), .. } => Some(error.code),
		_ => None,
	}
}

/// Makes what is about the same thing wait for each other.
#[derive(Debug)]
pub struct Locks<K>(Mutex<HashMap<K, Arc<tokio::sync::Mutex<()>>>>);

impl<K> Default for Locks<K> {
	fn default() -> Self {
		Self(Mutex::default())
	}
}

impl<K: Eq + Hash> Locks<K> {
	pub async fn lock(&self, key: K) -> OwnedMutexGuard<()> {
		self.get(key).lock_owned().await
	}

	/// Takes a place in the line right away, for what has to happen in the order
	/// of these calls. It comes up once the returned future is awaited.
	pub fn queue(&self, key: K) -> Turn {
		// A task that did a lot would only be told to come back later.
		let mut turn = Box::pin(tokio::task::unconstrained(self.get(key).lock_owned()));
		match turn.as_mut().poll(&mut task::Context::from_waker(Waker::noop())) {
			Poll::Ready(guard) => Box::pin(std::future::ready(guard)),
			Poll::Pending => turn,
		}
	}

	fn get(&self, key: K) -> Arc<tokio::sync::Mutex<()>> {
		let mut locks = self.0.lock();
		locks.retain(|_, lock| Arc::strong_count(lock) > 1);
		Arc::clone(locks.entry(key).or_default())
	}
}

pub type Turn = Pin<Box<dyn Future<Output = OwnedMutexGuard<()>> + Send>>;

/// Makes the actions on a user wait for each other.
#[derive(Debug, Default)]
pub struct Targets {
	locks: Locks<(GuildId, UserId)>,
	/// The unfinished actions, by their start, that are known to have happened,
	/// because only their case is not saved. A softban is there once its ban is
	/// lifted.
	done: Mutex<HashSet<(GuildId, UserId, OffsetDateTime)>>,
}

impl Targets {
	pub async fn lock(&self, guild: GuildId, user: UserId) -> OwnedMutexGuard<()> {
		self.locks.lock((guild, user)).await
	}

	pub fn queue(&self, guild: GuildId, user: UserId) -> Turn {
		self.locks.queue((guild, user))
	}
}

#[derive(Clone, Copy, PartialEq)]
pub enum Banned {
	BySkyra,
	BySomeoneElse,
}

/// What was read before acting.
struct Context {
	/// `None` when the action does not need it, or when a lift finds nobody.
	member: Option<Member>,
	/// The role of the action. For restrictions also the one that the user got
	/// before the setting changed.
	roles: Vec<RoleId>,
	/// The mutes to lift, newest first.
	mutes: Vec<Case>,
	/// The nickname to restore later.
	old_name: Option<String>,
}

impl Bot {
	/// Applies or lifts an action. It finishes even if the caller stops waiting,
	/// and a stopping process waits for it.
	pub async fn moderate(self: &Arc<Self>, request: Request) -> Result<Outcome> {
		let bot = Arc::clone(self);
		self.tasks.spawn(async move { bot.run(request).await }).await.expect("moderating does not panic")
	}

	async fn run(self: Arc<Self>, mut request: Request) -> Result<Outcome> {
		let asked_at = OffsetDateTime::now_utc();
		let lock = self.targets.lock(request.guild, request.user).await;
		self.finish_all_interrupted(request.guild, request.user).await?;
		let now = OffsetDateTime::now_utc();
		// The database keeps no more than that, and it identifies the action.
		let created_at = now.replace_microsecond(now.microsecond()).expect("it is the current one");
		let context = self.prepare_action(&request, asked_at).await?;
		let mut extra_data = remembered(&request, &context);

		// Saving a case is all that happens for the others.
		let is_away = matches!(request.action, Action::Timeout | Action::VoiceMute) && context.member.is_none();
		let is_remembered = request.action != Action::Warning && !is_away;
		let mut unfinished = None;
		if is_remembered {
			let data = UnfinishedCase {
				moderator_id: request.moderator.unwrap_or(self.me),
				kind: request.action.kind() as i16,
				undo: request.lift,
				ends: request.ends,
				duration: request.duration.and_then(|duration| duration.whole_milliseconds().try_into().ok()),
				reason: request.reason.clone(),
				extra_data: extra_data.clone(),
			};
			let action = UnfinishedAction { guild_id: request.guild, user_id: request.user, created_at, data };
			self.database.begin_action(&action).await?;
			unfinished = Some(action);
		}

		let mut notified = None;
		let mut message = None;
		if request.action.removes() && !request.lift {
			(notified, message) = self.notify(&request).await;
		}
		let logged_as = match request.action {
			Action::Nickname(_) => Some(AuditLogEventType::MemberUpdate),
			Action::Mute | Action::RoleAdd(_) | Action::RoleRemove(_) | Action::Restriction(_) => {
				Some(AuditLogEventType::MemberRoleUpdate)
			}
			_ => None,
		};
		if let (Some(kind), Some(moderator)) = (logged_as, request.moderator) {
			self.on_behalf(request.guild, kind, request.user.get(), moderator);
		}
		if !is_away && let Err(error) = self.act(&request, &context, &mut extra_data, created_at).await {
			// It would tell the user about something that did not happen.
			if let Some((channel, message)) = message {
				_ = self.http.delete_message(channel, message).await;
			}
			// After an unclear answer it may still happen, so it is looked up again.
			if let Some(action) = &unfinished
				&& !error.is_outage()
				&& let Err(error) = self.database.forget_action(action).await
			{
				tracing::warn!(guild = %request.guild, %error, "could not forget an action that did not happen");
			}
			return Err(error);
		}

		let case = self.finish(&request, &context.roles, extra_data, created_at).await.map_err(|error| {
			if unfinished.is_none() {
				return error.into();
			}
			// It may not be over for a softban, which knows by itself.
			if !matches!(request.action, Action::Softban { .. }) {
				self.targets.done.lock().insert((request.guild, request.user, created_at));
			}
			ModerationError::NotRecorded(error)
		})?;
		self.targets.done.lock().remove(&(request.guild, request.user, created_at));
		// The case comes first: without it, the end of an action runs again.
		if !request.action.removes() || request.lift {
			(notified, _) = self.notify(&request).await;
		}
		drop(lock);

		let username = request.username.take().or_else(|| context.member.map(|member| member.user.name));
		let evidence = request.evidence.take();
		let is_image_lost = if evidence.is_some() {
			!self.announce(case.clone(), username, evidence).await
		} else {
			let (bot, announced) = (Arc::clone(&self), case.clone());
			self.tasks.spawn(async move { bot.announce(announced, username, None).await });
			false
		};
		Ok(Outcome { case, notified, is_image_lost })
	}

	/// Completes or drops what a crash or an outage interrupted, starting with the
	/// oldest. The caller holds the lock of the user.
	async fn finish_all_interrupted(self: &Arc<Self>, guild: GuildId, user: UserId) -> Result<()> {
		for action in self.database.unfinished_actions(guild, user).await? {
			match self.finish_interrupted(&action).await {
				// It stays for later, in case Skyra is allowed to look again.
				Err(error) if !error.is_outage() => {
					tracing::warn!(%guild, %error, "could not look into an interrupted action");
				}
				result => result?,
			}
		}
		Ok(())
	}

	/// Completes or drops one of them. It must still exist, and the caller holds
	/// the lock of the user.
	pub async fn finish_interrupted(self: &Arc<Self>, unfinished: &UnfinishedAction) -> Result<()> {
		let UnfinishedAction { guild_id: guild, user_id: user, created_at, data } = unfinished.clone();
		let action =
			CaseKind::from_i16(data.kind).and_then(|kind| Action::of(kind, data.undo, data.extra_data.as_ref()));
		let Some(action) = action else {
			return Ok(self.database.forget_action(unfinished).await?);
		};
		// Someone did the same later, so what is in effect now is that.
		let (kinds, role) = match action {
			Action::Ban { .. } | Action::Softban { .. } => (vec![CaseKind::Ban, CaseKind::Softban], None),
			Action::RoleAdd(role) | Action::RoleRemove(role) => (vec![action.kind()], Some(role)),
			_ => (vec![action.kind()], None),
		};
		for kind in kinds {
			let latest = self.database.latest_case(guild, user, kind, role).await?;
			if latest.and_then(|case| case.created_at).is_some_and(|at| at > created_at) {
				self.targets.done.lock().remove(&(guild, user, created_at));
				return Ok(self.database.forget_action(unfinished).await?);
			}
		}
		let request = Request {
			guild,
			user,
			username: None,
			moderator: Some(data.moderator_id),
			action,
			lift: data.undo,
			ends: data.ends,
			duration: data.duration.map(Duration::milliseconds),
			reason: data.reason,
			evidence: None,
			message: DirectMessage::None,
		};
		// The setting may have changed since.
		let roles = self.roles(&request, data.extra_data.as_ref().and_then(role_of)).await?;
		let was_done = self.targets.done.lock().contains(&(guild, user, created_at));
		let is_done = was_done
			|| self.has_happened(&request, &roles, data.extra_data.as_ref(), created_at).await?
			|| (request.ends.is_some() && self.was_ended(&request, &roles, created_at).await?);
		// Its end would lift what someone else did since. Without an end, what
		// Skyra certainly did still gets its case.
		let is_replaceable = !request.lift && (!was_done || request.duration.is_some());
		let role = roles.first().copied();
		if !is_done || (is_replaceable && self.was_done_since(guild, user, &request.action, role, created_at).await?) {
			self.targets.done.lock().remove(&(guild, user, created_at));
			return Ok(self.database.forget_action(unfinished).await?);
		}
		tracing::info!(%guild, "completed an interrupted action");
		let case = self.finish(&request, &roles, data.extra_data, created_at).await?;
		self.targets.done.lock().remove(&(guild, user, created_at));
		let bot = Arc::clone(self);
		self.tasks.spawn(async move { bot.announce(case, None, None).await });
		Ok(())
	}

	/// Asks Discord whether an action is in effect that was not before.
	async fn has_happened(
		&self,
		request: &Request,
		roles: &[RoleId],
		extra_data: Option<&Value>,
		since: OffsetDateTime,
	) -> Result<bool> {
		let Request { guild, user, ref action, lift, .. } = *request;
		if matches!(action, Action::Ban { .. } | Action::Softban { .. }) {
			let ban = self.ban(guild, user).await?;
			if matches!(action, Action::Softban { .. }) && !lift && ban.is_none() {
				// She may have lifted it already.
				return self.is_logged(request, roles, since).await;
			}
			return Ok(if lift { ban.is_none() } else { ban == Some(Banned::BySkyra) });
		}
		let Some(member) = self.member(guild, user).await? else {
			return Ok(lift || *action == Action::Kick || self.is_still_logged(request, roles, since).await?);
		};
		let holds = || roles.iter().any(|role| member.roles.contains(role));
		Ok(match action {
			// A moderator may have given another one since.
			Action::Timeout if !lift && !times_of(extra_data).is_empty() => {
				member.communication_disabled_until.is_some_and(|until| times_of(extra_data).contains(&until.as_secs()))
			}
			Action::Timeout => is_timed_out(&member) != lift,
			Action::VoiceMute => member.mute != lift,
			Action::VoiceKick => !self.is_in_voice(guild, user).await?,
			Action::Nickname(nickname) => member.nick == *nickname,
			Action::RoleAdd(_) => holds() != lift,
			Action::RoleRemove(_) => holds() == lift,
			// The new role, or for a lift any of them.
			Action::Restriction(_) if !lift => roles.first().is_some_and(|role| member.roles.contains(role)),
			Action::Restriction(_) => !holds(),
			Action::Mute => !roles.is_empty() && !holds(),
			Action::Ban { .. } | Action::Softban { .. } | Action::Kick | Action::Warning => false,
		})
	}

	/// Whether Skyra ended an action that is active again, because someone else
	/// did the same since. Ending it a second time would lift that.
	async fn was_ended(&self, request: &Request, roles: &[RoleId], since: OffsetDateTime) -> Result<bool> {
		let Request { guild, user, ref action, ends, .. } = *request;
		if matches!(action, Action::Ban { .. }) {
			return Ok(self.ban(guild, user).await? != Some(Banned::BySkyra));
		}
		let mut since = since;
		if let Some(id) = ends
			&& let Some(start) = self.database.case(guild, id).await?.and_then(|case| case.created_at)
		{
			// What came before that ended an earlier case.
			since = since.max(start + Duration::MINUTE);
		}
		self.is_logged(request, roles, since).await
	}

	/// Whether the audit log says that Skyra did it.
	async fn is_logged(&self, request: &Request, roles: &[RoleId], since: OffsetDateTime) -> Result<bool> {
		self.look_up(request, roles, since, false).await
	}

	/// Whether the audit log says that Skyra did it, and that nobody undid it
	/// since.
	async fn is_still_logged(&self, request: &Request, roles: &[RoleId], since: OffsetDateTime) -> Result<bool> {
		self.look_up(request, roles, since, true).await
	}

	async fn look_up(
		&self,
		request: &Request,
		roles: &[RoleId],
		since: OffsetDateTime,
		must_last: bool,
	) -> Result<bool> {
		let Request { guild, user, ref action, lift, .. } = *request;
		let role = roles.first().copied();
		let update = AuditLogEventType::MemberUpdate;
		let (kind, change) = match action {
			Action::Ban { .. } | Action::Softban { .. } if lift => (AuditLogEventType::MemberBanRemove, None),
			Action::Ban { .. } | Action::Softban { .. } => (AuditLogEventType::MemberBanAdd, None),
			Action::Timeout => (update, Some(("communication_disabled_until", None))),
			Action::VoiceMute => (update, Some(("mute", Some(json!(!lift))))),
			Action::Nickname(nickname) => (update, Some(("nick", Some(json!(nickname))))),
			Action::Kick | Action::VoiceKick | Action::Warning => return Ok(false),
			Action::Mute | Action::RoleAdd(_) | Action::RoleRemove(_) | Action::Restriction(_) => {
				(AuditLogEventType::MemberRoleUpdate, None)
			}
		};
		let is_given = matches!(action, Action::RoleRemove(_)) == lift;
		let mut is_undone = None;
		// The clocks may differ a little.
		let is_logged = self.is_in_audit_log(guild, user, kind, since - Duration::MINUTE, |entry| {
			let is_same = match &change {
				Some((key, Some(value))) => entry.has_new(key, value),
				Some((key, None)) => entry.has(key),
				None if kind == AuditLogEventType::MemberRoleUpdate => {
					role.is_some_and(|role| entry.has_role(role, is_given))
				}
				None => true,
			};
			// The newest entry about it comes first, and says how it is now.
			if must_last && is_undone.is_none() {
				let is_opposite = match &change {
					Some((key, Some(_))) => entry.has(key) && !is_same,
					Some((key, None)) => entry.has_new(key, &Value::Null),
					None => role.is_some_and(|role| entry.has_role(role, !is_given)),
				};
				if is_opposite {
					is_undone = Some(true);
					return true;
				}
				if is_same {
					is_undone = Some(false);
				}
			}
			entry.user_id == Some(self.me) && is_same
		});
		// Without the audit log, it more likely did not happen.
		Ok(is_logged.await?.unwrap_or(false) && is_undone != Some(true))
	}

	/// `None` when the user is not in the guild.
	pub async fn member(&self, guild: GuildId, user: UserId) -> Result<Option<Member>> {
		match self.http.guild_member(guild, user).await {
			Ok(response) => Ok(Some(response.model().await?)),
			Err(error) => match ModerationError::from(error) {
				ModerationError::NotMember => Ok(None),
				error => Err(error),
			},
		}
	}

	async fn is_in_voice(&self, guild: GuildId, user: UserId) -> Result<bool> {
		match self.http.user_voice_state(guild, user).await {
			Ok(response) => Ok(response.model().await?.channel_id.is_some()),
			Err(error) if error_code(&error) == Some(10_065) => Ok(false),
			Err(error) => Err(error.into()),
		}
	}

	/// The roles that an action gives or takes, the most important first. An
	/// action that already began `used` the role that the setting had then.
	async fn roles(&self, request: &Request, used: Option<RoleId>) -> Result<Vec<RoleId>> {
		let settings = self.settings.get(request.guild).await?;
		Ok(match request.action {
			Action::RoleAdd(role) | Action::RoleRemove(role) => vec![role],
			Action::Mute => settings.roles_muted.into_iter().collect(),
			Action::Restriction(restriction) => {
				let latest =
					self.database.latest_case(request.guild, request.user, request.action.kind(), None).await?;
				let given = latest.filter(Case::is_open).and_then(|case| role_of(case.extra_data.as_ref()?));
				let current = used.or_else(|| restriction.role(&settings));
				if current.is_none() && !request.lift {
					return Err(ModerationError::RoleNotConfigured);
				}
				let replaced = current.map(|role| settings.replaced(request.user, role)).unwrap_or_default();
				let earlier = given.into_iter().chain(replaced).filter(|role| Some(*role) != current);
				// The first has to stay the first.
				let earlier = earlier.collect::<BTreeSet<_>>();
				current.into_iter().chain(earlier).collect()
			}
			_ => vec![],
		})
	}

	/// Checks everything that can be known before acting.
	async fn prepare_action(&self, request: &Request, asked_at: OffsetDateTime) -> Result<Context> {
		let Request { guild, user, ref action, lift, .. } = *request;
		let settings = self.settings.get(guild).await?;
		let permission = action.permission();
		if !self.has_permission(guild, permission) {
			return Err(ModerationError::MissingPermission(permission));
		}
		if *action == Action::Timeout && !lift && request.duration.is_none_or(|duration| !duration.is_positive()) {
			return Err(ModerationError::NoDuration);
		}

		// Several messages of the same user can ask for it while it is being done.
		if request.moderator.is_none()
			&& !lift
			&& action.removes()
			&& self.removal_since(guild, user, asked_at - RECENT).await?.is_some()
		{
			return Err(ModerationError::AlreadyActive);
		}

		let ending = match request.ends {
			Some(id) => Some(self.ending(guild, user, action, id).await?),
			None => None,
		};

		let mut roles = self.roles(request, None).await?;
		let mut problem = None;
		// Without the muted role, those that the mute took still have to come back.
		// Of the two roles of a restriction, the one to take may be gone.
		roles.retain(|role| match self.check_role(guild, *role) {
			Ok(()) => true,
			Err(error) => {
				if !matches!((&error, action), (ModerationError::RoleNotConfigured, Action::Mute)) {
					problem.get_or_insert(error);
				}
				false
			}
		});
		if let Some(problem) = problem {
			let is_current =
				|role| matches!(action, Action::Restriction(restriction) if restriction.role(&settings) == role);
			let is_enough = match (&problem, lift) {
				(ModerationError::RoleNotConfigured, true) => !roles.is_empty(),
				(_, true) => false,
				(_, false) => !roles.is_empty() && is_current(roles.first().copied()),
			};
			if !is_enough {
				return Err(problem);
			}
		}

		let mut context = Context { member: None, roles, mutes: vec![], old_name: None };
		if matches!(action, Action::Ban { .. } | Action::Softban { .. }) {
			// A softban would lift the ban.
			if !lift && self.ban(guild, user).await?.is_some() {
				return Err(ModerationError::AlreadyActive);
			}
			return Ok(context);
		}
		if *action == Action::Warning && lift {
			return Ok(context);
		}

		let gives_back =
			lift && matches!(action, Action::Mute | Action::Restriction(_) | Action::Timeout | Action::VoiceMute);
		context.member = self.member(guild, user).await?;
		// For these, it would apply again when they come back.
		if context.member.is_none() && !gives_back {
			return Err(ModerationError::NotMember);
		}
		if *action == Action::Mute {
			context.mutes = self.current_mutes(guild, user).await?;
		}
		let latest = match action {
			Action::Timeout | Action::VoiceMute if context.member.is_none() => {
				self.database.latest_case(guild, user, action.kind(), None).await?
			}
			_ => None,
		};

		let is_active = {
			let is_sticky =
				|role| settings.sticky_roles.iter().any(|sticky| sticky.user == user && sticky.roles.contains(&role));
			let holds = |role: RoleId| match &context.member {
				// A mute may have taken the role of a restriction.
				Some(member) => member.roles.contains(&role) || (gives_back && is_sticky(role)),
				None => is_sticky(role),
			};
			let holds_any = || context.roles.iter().any(|role| holds(*role));
			match (action, &context.member) {
				(Action::Timeout, Some(member)) => is_timed_out(member),
				(Action::VoiceMute, Some(member)) => member.mute,
				(Action::Nickname(nickname), Some(member)) => {
					// Someone may have chosen another one in the meantime.
					match ending.as_ref().and_then(|case| case.extra_data.as_ref()?.get(NEW_NAME)) {
						Some(given) => member.nick.as_deref() == given.as_str(),
						None => (member.nick == *nickname) != lift,
					}
				}
				(Action::RoleRemove(role), Some(_)) => !holds(*role),
				(Action::Timeout | Action::VoiceMute, None) => latest.is_some_and(|case| {
					case.is_open()
						&& case.expires_at().is_none_or(|end| end > OffsetDateTime::now_utc() || request.ends.is_some())
				}),
				(Action::Mute, _) => !context.mutes.is_empty() || holds_any(),
				(Action::Restriction(_), _) if !lift => context.roles.first().is_some_and(|role| holds(*role)),
				(Action::RoleAdd(_) | Action::Restriction(_), _) => holds_any(),
				_ => lift,
			}
		};
		if is_active != lift {
			return Err(if lift { ModerationError::NotActive } else { ModerationError::AlreadyActive });
		}
		if matches!(action, Action::Nickname(_)) && !lift {
			let nickname = context.member.as_ref().and_then(|member| member.nick.clone());
			context.old_name = self.lasting_name(guild, user, nickname).await?;
		}
		Ok(context)
	}

	/// The case to end, if its time is over and it is what keeps the action
	/// active. A later one may last longer, also if someone else did it.
	async fn ending(&self, guild: GuildId, user: UserId, action: &Action, id: i32) -> Result<Case> {
		// A moderator may have changed it since it was read.
		let case = self.database.case(guild, id).await?.filter(Case::is_open).ok_or(ModerationError::NotActive)?;
		if case.expires_at().is_none_or(|end| end > OffsetDateTime::now_utc()) {
			return Err(ModerationError::NotDue);
		}
		if let Some(Completes { role, .. }) = action.completes()
			&& let Some(latest) = self.database.latest_case(guild, user, action.kind(), role).await?
			&& latest.is_open()
			&& latest.id != id
		{
			return Err(ModerationError::NotActive);
		}
		if self.was_replaced(action, &case).await? {
			tracing::info!(%guild, case = id, "left an action alone that someone else did again");
			return Err(ModerationError::NotActive);
		}
		Ok(case)
	}

	/// What to call the user after a temporary nickname: what they are called
	/// now, or if that is temporary too, what they were called before it.
	async fn lasting_name(&self, guild: GuildId, user: UserId, current: Option<String>) -> Result<Option<String>> {
		let latest = self.database.latest_case(guild, user, CaseKind::SetNickname, None).await?;
		let Some(case) = latest.filter(|case| case.is_open() && case.duration.is_some()) else { return Ok(current) };
		let Some(data) = case.extra_data else { return Ok(current) };
		if data.get(NEW_NAME).is_some_and(|given| given.as_str() != current.as_deref()) {
			return Ok(current);
		}
		Ok(data.get("oldName").and_then(Value::as_str).map(ToOwned::to_owned))
	}

	/// The mute that is active and those that it overlapped with, newest first.
	/// Each may have taken roles.
	async fn current_mutes(&self, guild: GuildId, user: UserId) -> Result<Vec<Case>> {
		let filter = CaseFilter { user: Some(user), kind: Some(CaseKind::Mute), ..CaseFilter::default() };
		let mut mutes = Vec::<Case>::new();
		for case in self.database.cases(guild, filter, 100, 0).await? {
			if case.flags.contains(CaseFlags::ARCHIVED) {
				continue;
			}
			let is_current = match mutes.last() {
				None => case.is_open(),
				Some(next) => {
					!case.flags.contains(CaseFlags::UNDO)
						&& case.expires_at().zip(next.created_at).is_none_or(|(end, start)| end > start)
				}
			};
			if !is_current {
				break;
			}
			mutes.push(case);
		}
		Ok(mutes)
	}

	/// Whether Skyra can give and take a role.
	pub fn check_role(&self, guild: GuildId, id: RoleId) -> Result<()> {
		let check = self.store.read(guild, |guild| {
			let role = guild.roles.get(&id).ok_or(ModerationError::RoleNotConfigured)?;
			if role.managed {
				return Err(ModerationError::RoleManaged);
			}
			match &guild.me {
				Some(me) if !guild.outranks(&me.roles, &[id]) => Err(ModerationError::RoleAbove),
				_ => Ok(()),
			}
		});
		check.unwrap_or(Ok(()))
	}

	pub async fn ban(&self, guild: GuildId, user: UserId) -> Result<Option<Banned>> {
		match self.http.ban(guild, user).await {
			Ok(response) => {
				// Hers always have a reason that she wrote.
				let is_hers = response.model().await?.reason.is_some_and(|reason| render::is_audit_reason(&reason));
				Ok(Some(if is_hers { Banned::BySkyra } else { Banned::BySomeoneElse }))
			}
			Err(error) if error_code(&error) == Some(10_026) => Ok(None),
			Err(error) => Err(error.into()),
		}
	}

	/// Does it. If Discord does not say whether it happened, this looks it up.
	async fn act(
		&self,
		request: &Request,
		context: &Context,
		extra_data: &mut Option<Value>,
		created_at: OffsetDateTime,
	) -> Result<()> {
		let error = match self.ask(request, context, extra_data).await {
			Err(ModerationError::Discord(error)) if !is_refusal(&error) => error,
			result => return result,
		};
		tracing::warn!(guild = %request.guild, %error, "an action has no clear answer");
		let mut has_happened = Ok(false);
		for wait in [1, 3] {
			sleep(StdDuration::from_secs(wait)).await;
			has_happened = self.has_happened(request, &context.roles, extra_data.as_ref(), created_at).await;
			if let Ok(true) = has_happened {
				return Ok(());
			}
		}
		Err(if has_happened.is_ok() { ModerationError::Discord(error) } else { ModerationError::Unclear(error) })
	}

	async fn ask(&self, request: &Request, context: &Context, extra_data: &mut Option<Value>) -> Result<()> {
		let Request { guild, user, ref action, lift, .. } = *request;
		let http = &self.http;
		let reason = render::audit_reason(action.kind(), lift, request.reason.as_deref());
		let update = http.update_guild_member(guild, user).reason(&reason);

		match action {
			Action::Ban { delete_messages } | Action::Softban { delete_messages } if !lift => {
				http.create_ban(guild, user).delete_message_seconds(seconds(*delete_messages)).reason(&reason).await?;
			}
			Action::Ban { .. } | Action::Softban { .. } => {
				http.delete_ban(guild, user).reason(&reason).await?;
			}
			Action::Kick => {
				http.remove_guild_member(guild, user).reason(&reason).await?;
			}
			Action::Timeout => {
				let until = times_of(extra_data.as_ref()).last().filter(|_| !lift).map(|until| timestamp(*until));
				update.communication_disabled_until(until).await?;
			}
			Action::Warning => {}
			Action::Mute => self.unmute(request, context, &reason).await?,
			Action::VoiceMute => {
				update.mute(!lift).await?;
			}
			Action::VoiceKick => {
				update.channel_id(None).await?;
			}
			Action::Nickname(nickname) => {
				let response = update.nick(nickname.as_deref()).await?;
				// Discord may change it a little.
				if let Some(data) = extra_data
					&& !lift
					&& let Ok(member) = response.model().await
				{
					data[NEW_NAME] = json!(member.nick);
				}
			}
			Action::RoleAdd(role) | Action::RoleRemove(role) => {
				let give = matches!(action, Action::RoleAdd(_)) != lift;
				self.set_role(guild, user, *role, give, &reason).await?;
			}
			Action::Restriction(_) => {
				// The first is the one to give. The others are taken when it is there.
				let roles = if lift { &*context.roles } else { &context.roles[..1] };
				if let Some(member) = &context.member {
					for role in roles.iter().filter(|role| member.roles.contains(role) == lift) {
						self.set_role(guild, user, *role, !lift, &reason).await?;
					}
				}
			}
		}
		Ok(())
	}

	/// Does what comes after an action, and saves its case. It can run again if
	/// it fails.
	async fn finish(
		&self,
		request: &Request,
		roles: &[RoleId],
		extra_data: Option<Value>,
		created_at: OffsetDateTime,
	) -> aether_db::Result<Case> {
		let Request { guild, user, ref action, lift, .. } = *request;
		let mut new = NewCase {
			guild_id: guild,
			user_id: user,
			moderator_id: request.moderator.unwrap_or(self.me),
			kind: action.kind(),
			created_at,
			undo: lift,
			ends: request.ends,
			duration: request.duration.filter(|_| !lift),
			reason: request.reason.as_deref(),
			extra_data: extra_data.as_ref(),
			completes: action.completes(),
		};
		match action {
			Action::Restriction(_) if !lift => {
				if let [role, replaced @ ..] = roles {
					let reason = render::audit_reason(action.kind(), true, None);
					for role in replaced {
						if let Err(error) = self.set_role(guild, user, *role, false, &reason).await {
							tracing::warn!(%guild, %error, "could not take the earlier role of a restriction");
						}
					}
					self.set_sticky(guild, user, Some(*role), replaced).await?;
				}
			}
			Action::Restriction(_) | Action::Mute => {
				self.set_sticky(guild, user, None, roles).await?;
			}
			Action::Softban { .. } => {
				let reason = render::audit_reason(CaseKind::Softban, false, request.reason.as_deref());
				// Someone else may have banned them since.
				let was_over = self.targets.done.lock().contains(&(guild, user, created_at));
				if was_over || self.end_softban(guild, user, &reason).await {
					self.targets.done.lock().insert((guild, user, created_at));
				} else {
					// The timed actions keep trying.
					new.kind = CaseKind::Ban;
					new.duration = Some(Duration::SECOND);
				}
			}
			_ => {}
		}
		let mut attempt = 0;
		loop {
			match self.database.create_case(new).await {
				Ok(created) => return Ok(created.case),
				Err(error) if retry(&mut attempt, &error).await => {}
				Err(error) => return Err(error),
			}
		}
	}

	pub async fn set_role(&self, guild: GuildId, user: UserId, role: RoleId, give: bool, reason: &str) -> Result<()> {
		if give {
			self.http.add_guild_member_role(guild, user, role).reason(reason).await?;
		} else {
			self.http.remove_guild_member_role(guild, user, role).reason(reason).await?;
		}
		Ok(())
	}

	/// Returns whether the user is no longer banned.
	async fn end_softban(&self, guild: GuildId, user: UserId, reason: &str) -> bool {
		let mut attempt = 1;
		loop {
			match self.http.delete_ban(guild, user).reason(reason).await {
				Ok(_) => return true,
				Err(error) if error_code(&error) == Some(10_026) => return true,
				Err(error) if attempt == 3 => {
					tracing::warn!(%guild, %error, "a softban left the user banned for now");
					return false;
				}
				Err(_) => sleep(StdDuration::from_secs(attempt)).await,
			}
			attempt += 1;
		}
	}

	/// Takes the muted role and gives back the roles that the mutes took.
	async fn unmute(&self, request: &Request, context: &Context, reason: &str) -> Result<()> {
		let Request { guild, user, .. } = *request;
		if let Some(member) = &context.member {
			let mut lifted = self.lifted_restrictions(guild, user).await?;
			lifted.extend(self.ended_roles(guild, user, &context.mutes).await?);
			let taken = context.mutes.iter().filter_map(|case| case.extra_data.as_ref()?.as_array());
			let taken = taken.flatten().filter_map(|role| role.as_str()?.parse::<RoleId>().ok());
			let mut roles = member.roles.iter().copied().collect::<BTreeSet<_>>();
			roles.extend(taken.filter(|role| !lifted.contains(role) && self.check_role(guild, *role).is_ok()));
			for role in &context.roles {
				roles.remove(role);
			}
			let roles = roles.into_iter().collect::<Vec<_>>();
			self.http.update_guild_member(guild, user).roles(&roles).reason(reason).await?;
		}
		Ok(())
	}

	/// The roles of the restrictions that the user had and no longer has.
	async fn lifted_restrictions(&self, guild: GuildId, user: UserId) -> Result<Vec<RoleId>> {
		let settings = self.settings.get(guild).await?;
		let mut lifted = Vec::new();
		for restriction in Restriction::ALL {
			let kind = Action::Restriction(restriction).kind();
			let latest = self.database.latest_case(guild, user, kind, None).await?;
			if let Some(case) = latest.filter(|case| !case.is_open()) {
				lifted.extend(restriction.role(&settings));
				lifted.extend(case.extra_data.as_ref().and_then(role_of));
			}
		}
		Ok(lifted)
	}

	/// The temporary roles that ended after the mutes took them.
	async fn ended_roles(&self, guild: GuildId, user: UserId, mutes: &[Case]) -> Result<Vec<RoleId>> {
		// If there are several mutes, the first one took it.
		let mut taken = BTreeMap::<RoleId, Option<OffsetDateTime>>::new();
		for case in mutes {
			let roles = case.extra_data.as_ref().and_then(Value::as_array).into_iter().flatten();
			for role in roles.filter_map(|role| role.as_str()?.parse().ok()) {
				let taken_at = taken.entry(role).or_insert(case.created_at);
				*taken_at = (*taken_at).min(case.created_at);
			}
		}
		let mut ended = Vec::new();
		for (role, taken_at) in taken {
			let latest = self.database.latest_case(guild, user, CaseKind::RoleAdd, Some(role)).await?;
			let Some(case) = latest.filter(|case| !case.is_open()) else { continue };
			// If it ended before, the role was given again by hand.
			let is_undo = case.flags.contains(CaseFlags::UNDO);
			let ended_at = if is_undo { case.created_at } else { case.expires_at() };
			if ended_at.is_some_and(|ended_at| Some(ended_at) >= taken_at) {
				ended.push(role);
			}
		}
		Ok(ended)
	}

	/// Continues what applies to a member who left and came back.
	pub async fn welcome_back(&self, guild: GuildId, user: UserId) -> Result<()> {
		let _lock = self.targets.lock(guild, user).await;
		self.settle(guild, user, CaseKind::Timeout, true).await?;
		self.settle(guild, user, CaseKind::VoiceMute, false).await?;
		let settings = self.settings.get(guild).await?;
		let sticky = settings.sticky_roles.iter().find(|sticky| sticky.user == user);
		let is_muted =
			sticky.is_some_and(|sticky| settings.roles_muted.is_some_and(|role| sticky.roles.contains(&role)));
		// The others may let a muted member write. They come back with the unmute.
		let is_given = |role: RoleId| {
			!is_muted
				|| settings.roles_muted == Some(role)
				|| Restriction::ALL.iter().any(|restriction| restriction.role(&settings) == Some(role))
		};
		let roles = sticky.into_iter().flat_map(|sticky| sticky.roles.iter().copied());
		for role in roles.filter(|role| is_given(*role)) {
			if self.check_role(guild, role).is_ok() {
				self.set_role(guild, user, role, true, render::CAME_BACK).await?;
			}
		}
		Ok(())
	}

	/// Ends the voice mute of someone who joined a voice channel, which Discord
	/// does not allow before that.
	pub async fn end_voice_mute(&self, guild: GuildId, user: UserId) -> Result<()> {
		let _lock = self.targets.lock(guild, user).await;
		if let Some(case) = self.settle(guild, user, CaseKind::VoiceMute, true).await?
			&& case.is_open()
			&& case.expires_at().is_some_and(|end| end <= OffsetDateTime::now_utc())
		{
			self.database.hasten_task(guild, case.id).await?;
		}
		Ok(())
	}

	/// Does what a moderator lifted while the user was away, unless it is gone
	/// already. `can_lift` is whether Discord allows it now. Returns the latest
	/// case if nothing is owed.
	async fn settle(&self, guild: GuildId, user: UserId, kind: CaseKind, can_lift: bool) -> Result<Option<Case>> {
		let Some(case) = self.database.latest_case(guild, user, kind, None).await? else { return Ok(None) };
		let is_owed = case.flags.contains(CaseFlags::UNDO)
			&& !case.flags.contains(CaseFlags::COMPLETED)
			&& case.extra_data.as_ref().is_some_and(|data| data.get(AWAY).is_some());
		if !is_owed {
			return Ok(Some(case));
		}
		let Some(member) = self.member(guild, user).await? else { return Ok(None) };
		let is_active = if kind == CaseKind::Timeout { is_timed_out(&member) } else { member.mute };
		if is_active {
			if !can_lift {
				return Ok(None);
			}
			// It may be a new one of someone else.
			let key = if kind == CaseKind::Timeout { "communication_disabled_until" } else { "mute" };
			let is_theirs = match case.created_at {
				Some(start) => self.was_changed_since(guild, user, key, start).await?,
				None => false,
			};
			if !is_theirs {
				let reason = render::audit_reason(kind, true, case.reason.as_deref());
				let request = self.http.update_guild_member(guild, user).reason(&reason);
				match kind {
					CaseKind::Timeout => request.communication_disabled_until(None).await?,
					_ => request.mute(false).await?,
				};
			}
		}
		match self.database.close_case(guild, case.id, CaseFlags::COMPLETED).await {
			Err(CaseError::Database(error)) => Err(error.into()),
			_ => Ok(None),
		}
	}

	/// Changes which roles the user gets again when they come back.
	async fn set_sticky(
		&self,
		guild: GuildId,
		user: UserId,
		give: Option<RoleId>,
		take: &[RoleId],
	) -> aether_db::Result<()> {
		let mut attempt = 0;
		loop {
			let result = async {
				let mut settings = self.settings.edit(guild).await?;
				for role in take {
					settings.set_sticky(user, *role, false);
				}
				if let Some(role) = give {
					settings.set_sticky(user, role, true);
				}
				settings.save().await.map(drop)
			};
			match result.await {
				Err(error) if retry(&mut attempt, &error).await => {}
				result => return result,
			}
		}
	}

	/// Returns whether the message arrived, and where it is.
	async fn notify(&self, request: &Request) -> (Option<bool>, Option<(Id<ChannelMarker>, Id<MessageMarker>)>) {
		let moderator = match request.message {
			DirectMessage::None => return (None, None),
			DirectMessage::Anonymous => None,
			DirectMessage::Signed => request.moderator,
		};
		match self.database.moderation_dm(request.user).await {
			Ok(true) => {}
			Ok(false) => return (None, None),
			Err(error) => {
				tracing::error!(%error, "could not read whether a user wants messages");
				return (None, None);
			}
		}
		let Some(guild) = self.store.read(request.guild, |guild| guild.meta.name.clone()) else {
			return (None, None);
		};
		let text = render::notice(Notice {
			guild: &guild,
			kind: request.action.kind(),
			lift: request.lift,
			duration: request.duration,
			reason: request.reason.as_deref(),
			moderator,
		});
		match self.send_direct_message(request.user, &text).await {
			Ok(message) => (Some(true), Some(message)),
			Err(error) => {
				tracing::debug!(%error, "could not send a direct message");
				(Some(false), None)
			}
		}
	}

	pub async fn send_direct_message(
		&self,
		user: UserId,
		text: &str,
	) -> anyhow::Result<(Id<ChannelMarker>, Id<MessageMarker>)> {
		let channel = self.http.create_private_channel(user).await?.model().await?.id;
		let message = self.http.create_message(channel).content(text).await?.model().await?.id;
		Ok((channel, message))
	}

	/// Posts a case in the moderation log. Returns whether the image is there.
	pub async fn announce(&self, case: Case, username: Option<String>, evidence: Option<Evidence>) -> bool {
		let guild = case.guild_id;
		let Ok(settings) = self.settings.get(guild).await else { return false };
		let Some(channel) = settings.channels_logs_moderation else { return false };
		let username = match username {
			Some(username) => username,
			None => self.username(case.user_id).await,
		};
		let evidence = match evidence {
			Some(evidence) => self
				.download(&evidence)
				.await
				.map_err(reqwest::Error::without_url)
				.inspect_err(|error| tracing::warn!(%guild, case = case.id, %error, "could not keep an image"))
				.ok(),
			None => None,
		};

		let components = render::log(&case, &username, evidence.as_ref().map(|image| &*image.filename));
		let request = self
			.http
			.create_message(channel)
			.flags(MessageFlags::IS_COMPONENTS_V2)
			.components(&components)
			.attachments(evidence.as_slice());
		let message = match request.await {
			Ok(response) => response.model().await.ok(),
			Err(error) => {
				self.forget_log_channel(guild, channel, &error).await;
				None
			}
		};
		let Some(message) = message else { return false };
		let image = message.attachments.first().map(|image| &*image.url);
		if let Err(error) = self.database.set_case_log(&case, channel, message.id, image).await {
			tracing::warn!(%guild, %error, "could not save where a case is logged");
		}
		image.is_some()
	}

	/// Shows a change of a case in the moderation log.
	pub async fn update_log(&self, case: Case) {
		// Not everyone who sees the log may see the notes.
		if case.kind == Some(CaseKind::Note) {
			return;
		}
		let Some((channel, message)) = case.log else {
			self.announce(case, None, None).await;
			return;
		};
		let username = self.username(case.user_id).await;
		let image = case.image_url.as_deref().and_then(render::filename);
		let components = render::log(&case, &username, image);
		let Err(error) = self.http.update_message(channel, message).components(Some(&components)).await else { return };
		if error_code(&error) == Some(10_008) {
			self.announce(case, Some(username), None).await;
		} else {
			tracing::debug!(guild = %case.guild_id, %error, "could not edit the moderation log");
		}
	}

	async fn download(&self, evidence: &Evidence) -> reqwest::Result<Attachment> {
		let response = self.web.get(&evidence.url).send().await?.error_for_status()?;
		Ok(Attachment::from_bytes(evidence.filename.to_owned(), response.bytes().await?.into(), 0))
	}

	/// Turns off the logs in a channel when it no longer exists.
	pub async fn forget_log_channel(&self, guild: GuildId, channel: Id<ChannelMarker>, error: &twilight_http::Error) {
		if error_code(error) != Some(10_003) {
			tracing::debug!(%guild, %error, "could not post in a log");
			return;
		}
		let result = async {
			let mut settings = self.settings.edit(guild).await?;
			settings.forget_log_channel(channel);
			settings.save().await
		};
		if let Err(error) = result.await {
			tracing::warn!(%guild, %error, "could not turn the logs of a channel off");
		}
	}

	pub async fn username(&self, user: Option<UserId>) -> String {
		let name = async { Some(self.http.user(user?).await.ok()?.model().await.ok()?.name) };
		name.await.unwrap_or_else(|| "Unknown user".to_owned())
	}

	/// The case of a removal of the user a moment ago.
	pub async fn recent_removal(&self, guild: GuildId, user: UserId) -> Result<Option<Case>> {
		self.removal_since(guild, user, OffsetDateTime::now_utc() - RECENT).await
	}

	async fn removal_since(&self, guild: GuildId, user: UserId, since: OffsetDateTime) -> Result<Option<Case>> {
		let filter = CaseFilter { user: Some(user), without_notes: true, ..CaseFilter::default() };
		let latest = self.database.cases(guild, filter, 1, 0).await?.into_iter().next();
		Ok(latest.filter(|case| {
			matches!(case.kind, Some(CaseKind::Ban | CaseKind::Softban | CaseKind::Kick))
				&& !case.flags.contains(CaseFlags::UNDO)
				&& case.created_at.is_some_and(|created_at| created_at > since)
		}))
	}
}

/// What a case has to remember to undo the action.
fn remembered(request: &Request, context: &Context) -> Option<Value> {
	Some(match &request.action {
		Action::Timeout | Action::VoiceMute if context.member.is_none() => json!({ AWAY: true }),
		Action::Timeout if !request.lift => json!({ TIMES: [timeout_until(request.duration?)] }),
		Action::Nickname(nickname) if !request.lift => json!({ "oldName": context.old_name, NEW_NAME: nickname }),
		Action::Nickname(nickname) => json!({ "oldName": nickname }),
		Action::RoleAdd(role) | Action::RoleRemove(role) => json!({ "role": role }),
		Action::Restriction(_) => json!({ "role": context.roles.first()? }),
		_ => return None,
	})
}

pub fn role_of(extra_data: &Value) -> Option<RoleId> {
	extra_data.get("role")?.as_str()?.parse().ok()
}

/// When the timeout that Skyra set ends at Discord, in seconds. There are two
/// while she sets a long one again, because either may be the current one.
pub fn times_of(extra_data: Option<&Value>) -> Vec<i64> {
	let times = extra_data.and_then(|data| data.get(TIMES)?.as_array());
	times.into_iter().flatten().filter_map(Value::as_i64).collect()
}

pub fn timestamp(seconds: i64) -> Timestamp {
	Timestamp::from_secs(seconds).expect("the time is not far away")
}

fn is_timed_out(member: &Member) -> bool {
	let now = OffsetDateTime::now_utc().unix_timestamp();
	member.communication_disabled_until.is_some_and(|until| until.as_secs() > now)
}

/// Waits before saving something again. It already happened, so a short outage
/// of the database must not lose it. Returns `false` after a few times.
pub async fn retry(attempt: &mut u64, error: &aether_db::Error) -> bool {
	tracing::warn!(%error, attempt, "could not save an action");
	*attempt += 1;
	if *attempt > 2 {
		return false;
	}
	sleep(StdDuration::from_secs(*attempt * 2)).await;
	true
}

/// When a timeout ends, or the latest that Discord takes. The scheduler sets a
/// longer one again before that.
pub fn timeout_until(duration: Duration) -> i64 {
	// The clocks may differ a little.
	let duration = duration.min(MAXIMUM_TIMEOUT - Duration::MINUTE);
	(OffsetDateTime::now_utc() + duration).unix_timestamp()
}

fn seconds(duration: Duration) -> u32 {
	duration.whole_seconds().clamp(0, 7 * 86_400) as u32
}
