//! What Skyra does to a user, by a command or by herself: the action, the
//! direct message, the case and the moderation log.

use std::{
	collections::{BTreeSet, HashMap},
	sync::Arc,
	time::Duration as StdDuration,
};

use aether_db::{Case, CaseError, CaseFilter, CaseFlags, CaseKind, Completes, GuildSettings, MAXIMUM_TIMEOUT, NewCase};
use parking_lot::Mutex;
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime};
use tokio::{sync::OwnedMutexGuard, time::sleep};
use twilight_http::{api_error::ApiError, error::ErrorType, request::AuditLogReason};
use twilight_model::{
	channel::message::MessageFlags,
	guild::{Member, Permissions},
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
			Self::NotRecorded(_) | Self::Database(_) | Self::Unreadable(_) => true,
			Self::Discord(error) => {
				!matches!(error.kind(), ErrorType::Response { status, .. } if status.get() / 100 == 4)
			}
			_ => false,
		}
	}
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

/// Makes the actions on a user wait for each other.
#[derive(Debug, Default)]
pub struct Targets(Mutex<HashMap<(GuildId, UserId), Lock>>);

type Lock = Arc<tokio::sync::Mutex<()>>;

impl Targets {
	pub async fn lock(&self, guild: GuildId, user: UserId) -> OwnedMutexGuard<()> {
		let lock = {
			let mut locks = self.0.lock();
			locks.retain(|_, lock| Arc::strong_count(lock) > 1);
			Arc::clone(locks.entry((guild, user)).or_default())
		};
		lock.lock_owned().await
	}
}

/// What was read before acting.
struct Context {
	/// `None` when the action does not need it, or when a lift finds nobody.
	member: Option<Member>,
	/// The role of a mute or a restriction.
	role: Option<RoleId>,
	/// The mute to lift.
	mute: Option<Case>,
}

impl Bot {
	/// Applies or lifts an action. It finishes even if the caller stops waiting,
	/// and a stopping process waits for it.
	pub async fn moderate(self: &Arc<Self>, request: Request) -> Result<Outcome> {
		let bot = Arc::clone(self);
		self.tasks.spawn(async move { bot.run(request).await }).await.expect("moderating does not panic")
	}

	async fn run(self: Arc<Self>, request: Request) -> Result<Outcome> {
		let _lock = self.targets.lock(request.guild, request.user).await;
		let context = self.prepare_action(&request).await?;

		let mut notified = None;
		let mut message = None;
		if request.action.removes() && !request.lift {
			(notified, message) = self.notify(&request).await;
		}
		let extra_data = match self.act(&request, &context).await {
			Ok(extra_data) => extra_data,
			Err(error) => {
				// It would tell the user about something that did not happen.
				if let Some((channel, message)) = message {
					_ = self.http.delete_message(channel, message).await;
				}
				return Err(error);
			}
		};

		let case = self.record(&request, extra_data).await?;
		// The case comes first: without it, the end of an action runs again.
		if !request.action.removes() || request.lift {
			(notified, _) = self.notify(&request).await;
		}
		let bot = Arc::clone(&self);
		let announced = case.clone();
		let username = request.username.or_else(|| context.member.map(|member| member.user.name));
		self.tasks.spawn(async move { bot.announce(announced, username, request.evidence).await });
		Ok(Outcome { case, notified })
	}

	/// Checks everything that can be known before acting.
	async fn prepare_action(&self, request: &Request) -> Result<Context> {
		let Request { guild, user, ref action, lift, .. } = *request;
		let settings = self.settings.get(guild).await?;
		let permission = action.permission();
		let has_permission = self.store.read(guild, |guild| {
			guild.me.as_ref().is_none_or(|me| guild.permissions(self.me, &me.roles).contains(permission))
		});
		if has_permission == Some(false) {
			return Err(ModerationError::MissingPermission(permission));
		}
		if *action == Action::Timeout && !lift && request.duration.is_none_or(|duration| !duration.is_positive()) {
			return Err(ModerationError::NoDuration);
		}

		if request.moderator.is_none() && !lift && action.removes() && self.was_removed(guild, user).await? {
			return Err(ModerationError::AlreadyActive);
		}

		if let Some(id) = request.ends
			&& !self.is_last(guild, user, action, id).await?
		{
			return Err(ModerationError::NotActive);
		}

		let role = match action {
			Action::Restriction(restriction) => {
				Some(restriction.role(&settings).ok_or(ModerationError::RoleNotConfigured)?)
			}
			Action::RoleAdd(role) | Action::RoleRemove(role) => Some(*role),
			Action::Mute => settings.roles_muted,
			_ => None,
		};
		if let Some(role) = role {
			match self.check_role(guild, role) {
				// The roles that the mute took still have to come back.
				Err(ModerationError::RoleNotConfigured) if *action == Action::Mute => {}
				result => result?,
			}
		}

		let is_ban = matches!(action, Action::Ban { .. } | Action::Softban { .. });
		if is_ban {
			if matches!(action, Action::Ban { .. }) && !lift && self.is_banned(guild, user).await? {
				return Err(ModerationError::AlreadyActive);
			}
			return Ok(Context { member: None, role, mute: None });
		}
		if *action == Action::Warning && lift {
			return Ok(Context { member: None, role, mute: None });
		}

		let gives_back =
			lift && matches!(action, Action::Mute | Action::Restriction(_) | Action::Timeout | Action::VoiceMute);
		let member = match self.http.guild_member(guild, user).await {
			Ok(response) => Some(response.model().await?),
			Err(error) => match ModerationError::from(error) {
				// It would apply again when they come back.
				ModerationError::NotMember if gives_back => None,
				error => return Err(error),
			},
		};
		let mute = match action {
			Action::Mute => self.database.latest_case(guild, user, CaseKind::Mute, None).await?.filter(Case::is_open),
			_ => None,
		};

		let is_sticky =
			|role| settings.sticky_roles.iter().any(|sticky| sticky.user == user && sticky.roles.contains(&role));
		let holds = |role: RoleId| match &member {
			// A mute may have taken the role of a restriction.
			Some(member) => member.roles.contains(&role) || (gives_back && is_sticky(role)),
			None => is_sticky(role),
		};
		let is_active = match (action, &member) {
			(Action::Timeout, Some(member)) => member
				.communication_disabled_until
				.is_some_and(|until| until.as_secs() > OffsetDateTime::now_utc().unix_timestamp()),
			(Action::VoiceMute, Some(member)) => member.mute,
			(Action::Nickname(nickname), Some(member)) => (member.nick == *nickname) != lift,
			(Action::RoleRemove(role), Some(_)) => !holds(*role),
			(Action::Timeout | Action::VoiceMute, None) => {
				let latest = self.database.latest_case(guild, user, action.kind(), None).await?;
				latest.is_some_and(|case| {
					case.is_open()
						&& case.expires_at().is_none_or(|end| end > OffsetDateTime::now_utc() || request.ends.is_some())
				})
			}
			(Action::Mute, _) => mute.is_some() || role.is_some_and(holds),
			(Action::RoleAdd(_) | Action::Restriction(_), _) => role.is_some_and(holds),
			_ => lift,
		};
		if is_active == lift {
			Ok(Context { member, role, mute })
		} else if lift {
			Err(ModerationError::NotActive)
		} else {
			Err(ModerationError::AlreadyActive)
		}
	}

	/// Whether a case is what keeps the action active. A later one may last
	/// longer.
	async fn is_last(&self, guild: GuildId, user: UserId, action: &Action, id: i32) -> Result<bool> {
		let case = match action.completes() {
			Some(Completes { role, .. }) => self.database.latest_case(guild, user, action.kind(), role).await?,
			None => None,
		};
		match case {
			Some(case) if case.is_open() => Ok(case.id == id),
			_ => Ok(self.database.case(guild, id).await?.is_some_and(|case| case.is_open())),
		}
	}

	/// Whether Skyra can give and take a role.
	fn check_role(&self, guild: GuildId, id: RoleId) -> Result<()> {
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

	async fn is_banned(&self, guild: GuildId, user: UserId) -> Result<bool> {
		match self.http.ban(guild, user).await {
			Ok(_) => Ok(true),
			Err(error) if error_code(&error) == Some(10_026) => Ok(false),
			Err(error) => Err(error.into()),
		}
	}

	/// Does it, and returns what the case has to remember to undo it.
	async fn act(&self, request: &Request, context: &Context) -> Result<Option<Value>> {
		let Request { guild, user, ref action, lift, .. } = *request;
		let http = &self.http;
		let reason = render::audit_reason(action.kind(), lift, request.reason.as_deref());
		let update = || http.update_guild_member(guild, user).reason(&reason);

		match action {
			Action::Timeout | Action::VoiceMute if context.member.is_none() => {
				return Ok(Some(json!({ AWAY: true })));
			}
			Action::Ban { delete_messages } if !lift => {
				http.create_ban(guild, user).delete_message_seconds(seconds(*delete_messages)).reason(&reason).await?;
			}
			Action::Ban { .. } => {
				http.delete_ban(guild, user).reason(&reason).await?;
			}
			Action::Softban { delete_messages } => {
				http.create_ban(guild, user).delete_message_seconds(seconds(*delete_messages)).reason(&reason).await?;
				self.end_softban(guild, user, &reason).await?;
			}
			Action::Kick => {
				http.remove_guild_member(guild, user).reason(&reason).await?;
			}
			Action::Timeout => {
				let until = request.duration.filter(|_| !lift).map(timeout_until);
				update().communication_disabled_until(until).await?;
			}
			Action::Warning => {}
			Action::Mute => self.unmute(request, context, &reason).await?,
			Action::VoiceMute => {
				update().mute(!lift).await?;
			}
			Action::VoiceKick => {
				update().channel_id(None).await?;
			}
			Action::Nickname(nickname) => {
				update().nick(nickname.as_deref()).await?;
				if !lift {
					let old_name = context.member.as_ref().and_then(|member| member.nick.as_deref());
					return Ok(Some(json!({ "oldName": old_name })));
				}
			}
			Action::RoleAdd(role) | Action::RoleRemove(role) => {
				let give = matches!(action, Action::RoleAdd(_)) != lift;
				self.set_role(guild, user, *role, give, &reason).await?;
				return Ok(Some(json!({ "role": role })));
			}
			Action::Restriction(_) => {
				let role = context.role.expect("a restriction has a role");
				if context.member.is_some() {
					self.set_role(guild, user, role, !lift, &reason).await?;
				}
				self.set_sticky(guild, user, role, !lift).await;
			}
		}
		Ok(None)
	}

	pub async fn set_role(&self, guild: GuildId, user: UserId, role: RoleId, give: bool, reason: &str) -> Result<()> {
		if give {
			self.http.add_guild_member_role(guild, user, role).reason(reason).await?;
		} else {
			self.http.remove_guild_member_role(guild, user, role).reason(reason).await?;
		}
		Ok(())
	}

	/// The user stays banned if this fails, so it is tried a few times.
	async fn end_softban(&self, guild: GuildId, user: UserId, reason: &str) -> Result<()> {
		let mut attempt = 1;
		loop {
			match self.http.delete_ban(guild, user).reason(reason).await {
				Ok(_) => return Ok(()),
				Err(error) if error_code(&error) == Some(10_026) => return Ok(()),
				Err(error) if attempt == 3 => {
					tracing::error!(%guild, %error, "a softban left the user banned");
					return Err(error.into());
				}
				Err(_) => sleep(StdDuration::from_secs(attempt)).await,
			}
			attempt += 1;
		}
	}

	/// Takes the muted role and gives back the roles that the mute took.
	async fn unmute(&self, request: &Request, context: &Context, reason: &str) -> Result<()> {
		let Request { guild, user, .. } = *request;
		if let Some(member) = &context.member {
			let taken = context.mute.as_ref().and_then(|case| case.extra_data.as_ref()?.as_array());
			let taken = taken.into_iter().flatten().filter_map(|role| role.as_str()?.parse::<RoleId>().ok());
			let mut roles = member.roles.iter().copied().collect::<BTreeSet<_>>();
			let lifted = self.lifted_restrictions(guild, user).await?;
			roles.extend(taken.filter(|role| !lifted.contains(role) && self.check_role(guild, *role).is_ok()));
			if let Some(role) = context.role {
				roles.remove(&role);
			}
			let roles = roles.into_iter().collect::<Vec<_>>();
			self.http.update_guild_member(guild, user).roles(&roles).reason(reason).await?;
		}
		if let Some(role) = context.role {
			self.set_sticky(guild, user, role, false).await;
		}
		Ok(())
	}

	/// The roles of the restrictions that the user had and no longer has.
	async fn lifted_restrictions(&self, guild: GuildId, user: UserId) -> Result<Vec<RoleId>> {
		let settings = self.settings.get(guild).await?;
		let mut lifted = Vec::new();
		for restriction in Restriction::ALL {
			let Some(role) = restriction.role(&settings) else { continue };
			let kind = Action::Restriction(restriction).kind();
			let latest = self.database.latest_case(guild, user, kind, None).await?;
			if latest.is_some_and(|case| !case.is_open()) {
				lifted.push(role);
			}
		}
		Ok(lifted)
	}

	/// Continues what applies to a member who left and came back.
	pub async fn welcome_back(&self, guild: GuildId, user: UserId, is_timed_out: bool) -> Result<()> {
		let _lock = self.targets.lock(guild, user).await;
		if is_timed_out {
			self.settle(guild, user, CaseKind::Timeout).await?;
		}
		let settings = self.settings.get(guild).await?;
		let sticky = settings.sticky_roles.iter().find(|sticky| sticky.user == user);
		for role in sticky.into_iter().flat_map(|sticky| sticky.roles.iter().copied()) {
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
		if let Some(case) = self.settle(guild, user, CaseKind::VoiceMute).await?
			&& case.is_open()
			&& case.expires_at().is_some_and(|end| end <= OffsetDateTime::now_utc())
		{
			self.database.hasten_task(guild, case.id).await?;
		}
		Ok(())
	}

	/// Does what a moderator lifted while the user was away. Returns the latest
	/// case.
	async fn settle(&self, guild: GuildId, user: UserId, kind: CaseKind) -> Result<Option<Case>> {
		let Some(case) = self.database.latest_case(guild, user, kind, None).await? else { return Ok(None) };
		let is_owed = case.flags.contains(CaseFlags::UNDO)
			&& !case.flags.contains(CaseFlags::COMPLETED)
			&& case.extra_data.as_ref().is_some_and(|data| data.get(AWAY).is_some());
		if is_owed {
			let reason = render::audit_reason(kind, true, case.reason.as_deref());
			let request = self.http.update_guild_member(guild, user).reason(&reason);
			match kind {
				CaseKind::Timeout => request.communication_disabled_until(None).await?,
				_ => request.mute(false).await?,
			};
			match self.database.close_case(guild, case.id, CaseFlags::COMPLETED).await {
				Err(CaseError::Database(error)) => return Err(error.into()),
				_ => return Ok(None),
			}
		}
		Ok(Some(case))
	}

	/// Changes whether the user gets the role again when they come back. The
	/// action already happened, so a failure is only logged.
	async fn set_sticky(&self, guild: GuildId, user: UserId, role: RoleId, sticky: bool) {
		let result = async {
			let mut settings = self.settings.edit(guild).await?;
			settings.set_sticky(user, role, sticky);
			settings.save().await
		};
		if let Err(error) = result.await {
			tracing::error!(%guild, %error, "could not save a sticky role");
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

	async fn send_direct_message(
		&self,
		user: UserId,
		text: &str,
	) -> anyhow::Result<(Id<ChannelMarker>, Id<MessageMarker>)> {
		let channel = self.http.create_private_channel(user).await?.model().await?.id;
		let message = self.http.create_message(channel).content(text).await?.model().await?.id;
		Ok((channel, message))
	}

	/// Saves the case. The action already happened and may have an end to
	/// schedule, so a short outage of the database must not lose it.
	async fn record(&self, request: &Request, extra_data: Option<Value>) -> Result<Case> {
		let new = NewCase {
			guild_id: request.guild,
			user_id: request.user,
			moderator_id: request.moderator.unwrap_or(self.me),
			kind: request.action.kind(),
			undo: request.lift,
			ends: request.ends,
			duration: request.duration.filter(|_| !request.lift),
			reason: request.reason.as_deref(),
			extra_data: extra_data.as_ref(),
			completes: request.action.completes(),
		};
		let mut attempt = 1;
		loop {
			match self.database.create_case(new).await {
				Ok(created) => return Ok(created.case),
				Err(error) if attempt == 3 => {
					tracing::error!(guild = %request.guild, %error, "an action has no case");
					return Err(ModerationError::NotRecorded(error));
				}
				Err(_) => sleep(StdDuration::from_secs(attempt * 2)).await,
			}
			attempt += 1;
		}
	}

	/// Posts a case in the moderation log.
	pub async fn announce(&self, case: Case, username: Option<String>, evidence: Option<Evidence>) {
		let guild = case.guild_id;
		let Ok(settings) = self.settings.get(guild).await else { return };
		let Some(channel) = settings.channels_logs_moderation else { return };
		let username = match username {
			Some(username) => username,
			None => self.username(case.user_id).await,
		};
		let evidence = match evidence {
			Some(evidence) => self
				.download(&evidence)
				.await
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
		if let Some(message) = message
			&& let Err(error) = self
				.database
				.set_case_log(guild, case.id, channel, message.id, message.attachments.first().map(|image| &*image.url))
				.await
		{
			tracing::warn!(%guild, %error, "could not save where a case is logged");
		}
	}

	/// Shows a change of a case in the moderation log.
	pub async fn update_log(&self, case: Case) {
		let Some((channel, message)) = case.log else { return self.announce(case, None, None).await };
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

	/// Turns the moderation log off when its channel no longer exists.
	pub async fn forget_log_channel(&self, guild: GuildId, channel: Id<ChannelMarker>, error: &twilight_http::Error) {
		if error_code(error) != Some(10_003) {
			tracing::debug!(%guild, %error, "could not post in the moderation log");
			return;
		}
		let result = async {
			let mut settings = self.settings.edit(guild).await?;
			if settings.channels_logs_moderation == Some(channel) {
				settings.channels_logs_moderation = None;
			}
			settings.save().await
		};
		if let Err(error) = result.await {
			tracing::warn!(%guild, %error, "could not turn the moderation log off");
		}
	}

	pub async fn username(&self, user: Option<UserId>) -> String {
		let name = async { Some(self.http.user(user?).await.ok()?.model().await.ok()?.name) };
		name.await.unwrap_or_else(|| "Unknown user".to_owned())
	}

	/// Whether someone removed the user a moment ago.
	async fn was_removed(&self, guild: GuildId, user: UserId) -> Result<bool> {
		let filter = CaseFilter { user: Some(user), ..CaseFilter::default() };
		let latest = self.database.cases(guild, filter, 1, 0).await?;
		Ok(latest.first().is_some_and(|case| {
			matches!(case.kind, Some(CaseKind::Ban | CaseKind::Softban | CaseKind::Kick))
				&& case.created_at.is_some_and(|created_at| OffsetDateTime::now_utc() - created_at < RECENT)
		}))
	}
}

/// When a timeout ends, or the latest that Discord takes. The scheduler sets a
/// longer one again before that.
pub fn timeout_until(duration: Duration) -> Timestamp {
	// The clocks may differ a little.
	let duration = duration.min(MAXIMUM_TIMEOUT - Duration::MINUTE);
	let until = OffsetDateTime::now_utc() + duration;
	Timestamp::from_secs(until.unix_timestamp()).expect("the time is not far away")
}

fn seconds(duration: Duration) -> u32 {
	duration.whole_seconds().clamp(0, 7 * 86_400) as u32
}
