//! What others do without Skyra: bans, timeouts and roles from Discord's own
//! menus or from other apps.

use std::sync::Arc;

use aether_db::{Case, CaseKind, Completes, GuildSettings, NewCase};
use aether_store::Before;
use time::{Duration, OffsetDateTime};
use twilight_model::{
	gateway::payload::incoming::MemberUpdate,
	guild::{
		Permissions,
		audit_log::{AuditLogChange, AuditLogEntry, AuditLogEventType},
	},
	id::{
		Id,
		marker::{GuildMarker, RoleMarker, UserMarker},
	},
	util::Timestamp,
};

use crate::{
	audit::created_at,
	bot::Bot,
	moderation::{Action, Banned, ModerationError, retry, role_of, times_of},
	render::moderation::{self as render, By},
};

type GuildId = Id<GuildMarker>;
type RoleId = Id<RoleMarker>;
type UserId = Id<UserMarker>;

type Result<T, E = ModerationError> = std::result::Result<T, E>;

/// How long after an action of Skyra its event may arrive.
const RECENT: Duration = Duration::MINUTE;

/// An action that Skyra did not do.
#[derive(Clone, Debug)]
struct ByHand {
	kind: CaseKind,
	lift: bool,
	duration: Option<Duration>,
	/// When Discord ends a timeout, in seconds.
	until: Option<i64>,
	by: By,
	reason: Option<String>,
	at: OffsetDateTime,
}

impl ByHand {
	/// A timeout until then, or its end.
	fn timeout(until: Option<Timestamp>, by: By, reason: Option<String>, at: OffsetDateTime) -> Self {
		let duration = until.map(|until| round(time_of(until) - at)).filter(|duration| duration.is_positive());
		let until = until.map(|until| until.as_secs());
		Self { kind: CaseKind::Timeout, lift: duration.is_none(), duration, until, by, reason, at }
	}

	/// Whether the guild wants a case for it.
	fn is_wanted(&self, settings: &GuildSettings) -> bool {
		match self.kind {
			CaseKind::Ban if self.lift => settings.events_ban_remove,
			CaseKind::Ban => settings.events_ban_add,
			CaseKind::Timeout => settings.events_timeout,
			_ => false,
		}
	}
}

impl Bot {
	/// Handles an entry of the audit log, on another task. Discord only sends
	/// them where Skyra may view it. Called on the shard's task.
	pub fn audit(self: &Arc<Self>, guild: GuildId, entry: &AuditLogEntry) {
		let Some(user) = entry.target_id.map(|id| id.cast::<UserMarker>()) else { return };
		let at = created_at(entry.id);
		let reason = entry.reason.clone().filter(|reason| !reason.trim().is_empty());
		let by = entry.user_id.map_or(By::Unknown, By::User);
		// Skyra knows what she does.
		if entry.user_id == Some(self.me) {
			return;
		}
		match entry.action_type {
			AuditLogEventType::MemberRoleUpdate => self.role_given(guild, user, entry),
			AuditLogEventType::MemberBanAdd | AuditLogEventType::MemberBanRemove => {
				let lift = entry.action_type == AuditLogEventType::MemberBanRemove;
				self.record(
					guild,
					user,
					ByHand { kind: CaseKind::Ban, lift, duration: None, until: None, by, reason, at },
				);
			}
			AuditLogEventType::MemberUpdate => {
				for change in &entry.changes {
					let reason = reason.clone();
					match change {
						AuditLogChange::CommunicationDisabledUntil { new, .. } => {
							self.record(guild, user, ByHand::timeout(*new, by, reason, at));
						}
						AuditLogChange::Mute { new, .. } => {
							let lift = *new != Some(true);
							let kind = CaseKind::VoiceMute;
							self.record(
								guild,
								user,
								ByHand { kind, lift, duration: None, until: None, by, reason, at },
							);
						}
						_ => {}
					}
				}
			}
			// The entry does not say how long it is.
			AuditLogEventType::AutoModerationUserCommunicationDisabled => {
				let rule = entry.options.as_ref().and_then(|options| options.auto_moderation_rule_name.as_deref());
				let rule = rule.map(render::rule);
				let turn = self.targets.queue(guild, user);
				let bot = Arc::clone(self);
				self.tasks.spawn(async move {
					let lock = turn.await;
					let until = match bot.member(guild, user).await {
						Ok(member) => member.and_then(|member| member.communication_disabled_until),
						Err(error) => {
							return tracing::warn!(%guild, %error, "could not look up a timeout of AutoMod");
						}
					};
					let action = ByHand::timeout(until, By::AutoMod, rule, at);
					if action.lift {
						return;
					}
					let result = bot.save_by_hand(guild, user, &action).await;
					drop(lock);
					bot.recorded(guild, result).await;
				});
			}
			_ => {}
		}
	}

	/// Handles a ban or an unban where the audit log is hidden from Skyra.
	/// Called on the shard's task.
	pub fn ban_changed(self: &Arc<Self>, guild: GuildId, user: UserId, lift: bool) {
		if self.has_permission(guild, Permissions::VIEW_AUDIT_LOG) {
			return;
		}
		let at = OffsetDateTime::now_utc();
		self.record_unless_hers(
			guild,
			user,
			ByHand { kind: CaseKind::Ban, lift, duration: None, until: None, by: By::Unknown, reason: None, at },
		);
	}

	/// Handles a timeout where the audit log is hidden from Skyra. Called on the
	/// shard's task.
	pub fn timeout_changed(self: &Arc<Self>, event: &MemberUpdate, before: &Before) {
		let Before::Member { member, .. } = before else { return };
		let at = OffsetDateTime::now_utc();
		// Discord leaves the time of a timeout that ran out.
		let active = |until: i64| Some(until).filter(|until| *until > at.unix_timestamp());
		let previous = member.timeout_until.and_then(|until| active(until.into()));
		let next = event.communication_disabled_until;
		let is_same = previous == next.and_then(|next| active(next.as_secs()));
		if is_same || self.has_permission(event.guild_id, Permissions::VIEW_AUDIT_LOG) {
			return;
		}
		self.record_unless_hers(event.guild_id, event.user.id, ByHand::timeout(next, By::Unknown, None, at));
	}

	/// Saves an action on another task. After a reconnect, several of the same
	/// user can arrive at once, so they take their place in the line here.
	fn record(self: &Arc<Self>, guild: GuildId, user: UserId, action: ByHand) {
		let turn = self.targets.queue(guild, user);
		let bot = Arc::clone(self);
		self.tasks.spawn(async move {
			let lock = turn.await;
			let result = bot.save_by_hand(guild, user, &action).await;
			drop(lock);
			bot.recorded(guild, result).await;
		});
	}

	/// The same, for events that do not say who did it.
	fn record_unless_hers(self: &Arc<Self>, guild: GuildId, user: UserId, action: ByHand) {
		// She may be doing it right now.
		let turn = self.targets.queue(guild, user);
		let bot = Arc::clone(self);
		self.tasks.spawn(async move {
			let lock = turn.await;
			let result = match bot.is_hers(guild, user, &action).await {
				Ok(true) => return,
				Ok(false) => bot.save_by_hand(guild, user, &action).await,
				Err(error) => Err(error),
			};
			drop(lock);
			bot.recorded(guild, result).await;
		});
	}

	async fn recorded(&self, guild: GuildId, result: aether_db::Result<Option<Case>>) {
		match result {
			Ok(Some(case)) => {
				self.announce(case, None, None).await;
			}
			Ok(None) => {}
			Err(error) => tracing::error!(%guild, %error, "could not save an action made by hand"),
		}
	}

	/// Ends the earlier cases that no longer apply, and creates one if the guild
	/// wants it.
	async fn save_by_hand(&self, guild: GuildId, user: UserId, action: &ByHand) -> aether_db::Result<Option<Case>> {
		let completes = Completes { kinds: &[action.kind], role: None };
		let extra_data = action.by.to_json();
		let new = NewCase {
			guild_id: guild,
			user_id: user,
			moderator_id: if let By::User(user) = action.by { user } else { self.me },
			kind: action.kind,
			created_at: action.at,
			undo: action.lift,
			ends: None,
			duration: action.duration,
			reason: action.reason.as_deref(),
			extra_data: extra_data.as_ref(),
			completes: Some(completes),
		};
		let mut attempt = 0;
		loop {
			let result = async {
				if action.is_wanted(&*self.settings.get(guild).await?) {
					Ok(Some(self.database.create_case(new).await?.case))
				} else {
					self.database.complete_cases(guild, user, completes, action.at).await.map(|_| None)
				}
			};
			match result.await {
				Err(error) if retry(&mut attempt, &error).await => {}
				result => return result,
			}
		}
	}

	/// Whether an event comes from what Skyra did a moment ago.
	async fn is_hers(&self, guild: GuildId, user: UserId, action: &ByHand) -> aether_db::Result<bool> {
		let kinds: &[CaseKind] = match action.kind {
			CaseKind::Ban => &[CaseKind::Ban, CaseKind::Softban],
			_ => &[action.kind],
		};
		let unfinished = self.database.unfinished_actions(guild, user).await?;
		// An older one stays while Discord does not let her look into it.
		if unfinished.iter().any(|unfinished| {
			unfinished.created_at > action.at - RECENT && kinds.iter().any(|kind| *kind as i16 == unfinished.data.kind)
		}) {
			return Ok(true);
		}
		for kind in kinds {
			let Some(case) = self.database.latest_case(guild, user, *kind, None).await? else { continue };
			let is_lift = case.flags.contains(aether_db::CaseFlags::UNDO);
			let is_recent = case.created_at.is_some_and(|created_at| created_at > action.at - RECENT);
			let is_same = match kind {
				// It is a ban and an unban.
				CaseKind::Softban => is_recent,
				// She may set a long one again, or lift it when they come back.
				CaseKind::Timeout if action.lift => is_lift,
				CaseKind::Timeout => {
					action.until.is_some_and(|until| times_of(case.extra_data.as_ref()).contains(&until))
				}
				_ => is_recent && is_lift == action.lift,
			};
			if is_same {
				return Ok(true);
			}
		}
		Ok(false)
	}

	/// Lifts a voice mute that is over, now that its member is connected, or
	/// ends its case if someone else lifted it. Called on the shard's task.
	pub fn voice_changed(self: &Arc<Self>, guild: GuildId, user: UserId, is_muted: bool) {
		if !is_muted {
			return self.voice_unmuted(guild, user);
		}
		let bot = Arc::clone(self);
		tokio::spawn(async move {
			if let Err(error) = bot.end_voice_mute(guild, user).await {
				tracing::warn!(%guild, %error, "could not end a voice mute");
			}
		});
	}

	/// Ends the case of a voice mute that someone lifted where the audit log is
	/// hidden from Skyra. Called on the shard's task.
	fn voice_unmuted(self: &Arc<Self>, guild: GuildId, user: UserId) {
		if self.has_permission(guild, Permissions::VIEW_AUDIT_LOG) {
			return;
		}
		let bot = Arc::clone(self);
		self.tasks.spawn(async move {
			if let Err(error) = bot.end_lifted_voice_mute(guild, user).await {
				tracing::warn!(%guild, %error, "could not end the case of a voice mute");
			}
		});
	}

	async fn end_lifted_voice_mute(&self, guild: GuildId, user: UserId) -> Result<()> {
		let kind = CaseKind::VoiceMute;
		let latest = self.database.latest_case(guild, user, kind, None).await?;
		if !latest.is_some_and(|case| case.is_open() && case.duration.is_some()) {
			return Ok(());
		}
		let _lock = self.targets.lock(guild, user).await;
		// The event may be older than the mute.
		if self.member(guild, user).await?.is_some_and(|member| !member.mute) {
			let completes = Completes { kinds: &[kind], role: None };
			self.database.complete_cases(guild, user, completes, OffsetDateTime::now_utc()).await?;
		}
		Ok(())
	}

	/// Whether someone else did the same as a case since it began, so its end must
	/// not lift what they did.
	pub async fn was_replaced(&self, action: &Action, case: &Case) -> Result<bool> {
		let (Some(user), Some(start)) = (case.user_id, case.created_at) else {
			return Ok(false);
		};
		let role = case.extra_data.as_ref().and_then(role_of);
		self.was_done_since(case.guild_id, user, action, role, start).await
	}

	/// Whether someone else changed the timeout or the voice mute of a member
	/// since then.
	pub async fn was_changed_since(
		&self,
		guild: GuildId,
		user: UserId,
		key: &str,
		start: OffsetDateTime,
	) -> Result<bool> {
		let is_theirs = self.is_in_audit_log(guild, user, AuditLogEventType::MemberUpdate, start, |entry| {
			entry.user_id != Some(self.me) && entry.has(key)
		});
		Ok(is_theirs.await?.unwrap_or(false))
	}

	/// Whether someone else did the same since then. Skyra may have been offline
	/// when it happened, so this asks Discord.
	pub async fn was_done_since(
		&self,
		guild: GuildId,
		user: UserId,
		action: &Action,
		role: Option<RoleId>,
		start: OffsetDateTime,
	) -> Result<bool> {
		let (kind, key, given) = match action {
			Action::Ban { .. } => {
				if self.ban(guild, user).await? != Some(Banned::BySomeoneElse) {
					return Ok(false);
				}
				(AuditLogEventType::MemberBanAdd, None, false)
			}
			Action::VoiceMute => (AuditLogEventType::MemberUpdate, Some("mute"), false),
			Action::RoleAdd(_) | Action::Restriction(_) => (AuditLogEventType::MemberRoleUpdate, None, true),
			Action::RoleRemove(_) => (AuditLogEventType::MemberRoleUpdate, None, false),
			_ => return Ok(false),
		};
		let is_replaced = self.is_in_audit_log(guild, user, kind, start, |entry| {
			let is_same = match (kind, key) {
				(_, Some(key)) => entry.has(key),
				// Other apps give members the roles they had when they come back.
				(AuditLogEventType::MemberRoleUpdate, _) => {
					!(given && entry.is_by_bot) && role.is_some_and(|role| entry.has_role(role, given))
				}
				_ => true,
			};
			entry.user_id != Some(self.me) && is_same
		});
		let is_ban = matches!(action, Action::Ban { .. });
		Ok(is_replaced.await?.unwrap_or(is_ban))
	}
}

/// What the moderator chose. Discord counts from a moment before the entry.
fn round(duration: Duration) -> Duration {
	let minutes = Duration::minutes((duration + Duration::seconds(30)).whole_minutes());
	if (minutes - duration).abs() <= Duration::seconds(5) { minutes } else { duration }
}

fn time_of(timestamp: Timestamp) -> OffsetDateTime {
	let nanoseconds = i128::from(timestamp.as_micros()) * 1000;
	OffsetDateTime::from_unix_timestamp_nanos(nanoseconds).expect("Discord's times are valid")
}
