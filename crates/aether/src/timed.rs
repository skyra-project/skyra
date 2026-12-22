//! Ends the actions that have a duration.

use std::{sync::Arc, time::Duration as StdDuration};

use aether_db::{Case, CaseError, CaseFlags, CaseKind, ModerationTask, ScheduleRow};
use time::{Duration, OffsetDateTime};
use tokio::{
	task::JoinSet,
	time::{Instant, MissedTickBehavior, interval},
};
use twilight_http::request::AuditLogReason;

use crate::{
	bot::Bot,
	moderation::{Action, DirectMessage, ModerationError, Request, Restriction, timeout_until},
	render::moderation as render,
};

/// How often to look for actions to end.
const TICK: StdDuration = StdDuration::from_secs(5);
/// How many to end at once.
const BATCH: i64 = 50;
/// How long Discord may take to send the guilds after a start.
const STARTING: StdDuration = StdDuration::from_secs(600);
/// How long to keep trying to end an action.
const PATIENCE: Duration = Duration::days(30);

/// Runs until it is dropped.
pub async fn run(bot: Arc<Bot>) {
	let started = Instant::now();
	let mut tick = interval(TICK);
	tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
	loop {
		tick.tick().await;
		match bot.database.due_moderation_tasks(OffsetDateTime::now_utc(), BATCH).await {
			Ok(rows) => {
				let is_starting = started.elapsed() < STARTING;
				let ends = rows.into_iter().map(|row| {
					let bot = Arc::clone(&bot);
					async move {
						let id = row.id;
						if let Err(error) = bot.end(row, is_starting).await {
							tracing::error!(row = id, %error, "could not update a timed action");
						}
					}
				});
				ends.collect::<JoinSet<_>>().join_all().await;
			}
			Err(error) => tracing::error!(%error, "could not read the timed actions"),
		}
	}
}

impl Bot {
	async fn end(self: &Arc<Self>, row: ScheduleRow, is_starting: bool) -> aether_db::Result<()> {
		let now = OffsetDateTime::now_utc();
		let Ok(task) = serde_json::from_value::<ModerationTask>(row.data.0) else {
			tracing::warn!(row = row.id, "dropped a timed action that cannot be read");
			return self.database.delete_task(row.id).await;
		};
		// The case has what the row says too, and is up to date.
		let Some(case) = self.database.case(task.guild_id, task.case_id).await? else {
			return self.database.delete_task(row.id).await;
		};
		let is_closed = case.flags.intersects(CaseFlags::UNDO | CaseFlags::ARCHIVED | CaseFlags::COMPLETED);
		let Some(end) = case.expires_at().filter(|_| !is_closed) else {
			return self.database.delete_task(row.id).await;
		};

		match self.store.read(case.guild_id, |guild| guild.available) {
			Some(true) => {}
			None if !is_starting => return self.retry_end(row.id, &case, end, now).await,
			_ => return self.database.postpone_task(row.id, now + Duration::minutes(1)).await,
		}
		if case.kind == Some(CaseKind::Timeout) && end > now {
			return self.renew_timeout(row.id, &case, end, now).await;
		}
		// Discord ended the timeout by itself.
		let Some(request) = self.end_request(&case).await? else {
			return self.complete(row.id, &case).await;
		};
		match self.moderate(request).await {
			// There is nothing left to end.
			Ok(_)
			| Err(
				ModerationError::NotActive
				| ModerationError::NotMember
				| ModerationError::RoleNotConfigured
				| ModerationError::RoleManaged,
			) => self.complete(row.id, &case).await,
			Err(error) => {
				tracing::warn!(guild = %case.guild_id, case = case.id, %error, "could not end a timed action");
				self.retry_end(row.id, &case, end, now).await
			}
		}
	}

	/// `None` when Skyra has nothing to do at the end of the case.
	async fn end_request(&self, case: &Case) -> aether_db::Result<Option<Request>> {
		let extra = |key| case.extra_data.as_ref()?.get(key)?.as_str();
		let role = || extra("role")?.parse().ok();
		let action = match case.kind {
			Some(CaseKind::Ban) => Some(Action::Ban { delete_messages: Duration::ZERO }),
			Some(CaseKind::Mute) => Some(Action::Mute),
			Some(CaseKind::VoiceMute) => Some(Action::VoiceMute),
			Some(CaseKind::Warning) => Some(Action::Warning),
			Some(CaseKind::RestrictedAttachment) => Some(Action::Restriction(Restriction::Attachment)),
			Some(CaseKind::RestrictedEmbed) => Some(Action::Restriction(Restriction::Embed)),
			Some(CaseKind::RestrictedEmoji) => Some(Action::Restriction(Restriction::Emoji)),
			Some(CaseKind::RestrictedReaction) => Some(Action::Restriction(Restriction::Reaction)),
			Some(CaseKind::RestrictedVoice) => Some(Action::Restriction(Restriction::Voice)),
			Some(CaseKind::SetNickname) => Some(Action::Nickname(extra("oldName").map(ToOwned::to_owned))),
			Some(CaseKind::RoleAdd) => role().map(Action::RoleAdd),
			Some(CaseKind::RoleRemove) => role().map(Action::RoleRemove),
			Some(CaseKind::Timeout | CaseKind::Kick | CaseKind::Softban | CaseKind::VoiceKick) | None => None,
		};
		let (Some(action), Some(user)) = (action, case.user_id) else {
			return Ok(None);
		};
		let settings = self.settings.get(case.guild_id).await?;
		Ok(Some(Request {
			guild: case.guild_id,
			user,
			username: None,
			moderator: None,
			action,
			lift: true,
			duration: None,
			reason: case.duration.map(render::expired),
			image_url: None,
			message: if settings.messages_moderation_dm { DirectMessage::Anonymous } else { DirectMessage::None },
		}))
	}

	/// Sets a timeout again that lasts longer than Discord allows.
	async fn renew_timeout(
		&self,
		row: i32,
		case: &Case,
		end: OffsetDateTime,
		now: OffsetDateTime,
	) -> aether_db::Result<()> {
		let Some(user) = case.user_id else {
			return self.database.delete_task(row).await;
		};
		let reason = render::audit_reason(CaseKind::Timeout, false, case.reason.as_deref());
		let request = self
			.http
			.update_guild_member(case.guild_id, user)
			.communication_disabled_until(Some(timeout_until(end - now)))
			.reason(&reason);
		let next = match request.await {
			Ok(_) => case.next_run(now).unwrap_or(end),
			// They may come back, or Skyra may get the permission again.
			Err(error) => {
				tracing::debug!(guild = %case.guild_id, case = case.id, %error, "could not renew a timeout");
				end.min(now + Duration::HOUR)
			}
		};
		self.database.postpone_task(row, next).await
	}

	/// Waits longer the more time has passed, and gives up in the end.
	async fn retry_end(
		&self,
		row: i32,
		case: &Case,
		end: OffsetDateTime,
		now: OffsetDateTime,
	) -> aether_db::Result<()> {
		let overdue = now - end;
		if overdue > PATIENCE {
			tracing::warn!(guild = %case.guild_id, case = case.id, "gave up on ending a timed action");
			return self.complete(row, case).await;
		}
		self.database.postpone_task(row, now + overdue.clamp(Duration::seconds(30), Duration::DAY)).await
	}

	async fn complete(&self, row: i32, case: &Case) -> aether_db::Result<()> {
		match self.database.close_case(case.guild_id, case.id, CaseFlags::COMPLETED).await {
			Ok(_) => Ok(()),
			Err(CaseError::Database(error)) => Err(error),
			Err(_) => self.database.delete_task(row).await,
		}
	}
}
