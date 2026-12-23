//! Ends the actions and lockdowns that have a duration.

use std::{collections::HashSet, hash::Hash, sync::Arc, time::Duration as StdDuration};

use aether_db::{Case, CaseError, CaseFlags, CaseKind, ModerationTask, SavedLockdown, ScheduleRow, UnfinishedAction};
use serde_json::json;
use time::{Duration, OffsetDateTime};
use tokio::{
	task::JoinSet,
	time::{Instant, MissedTickBehavior, interval},
};
use twilight_http::request::AuditLogReason;
use twilight_model::{
	guild::audit_log::AuditLogEventType,
	id::{Id, marker::UserMarker},
};

use crate::{
	bot::Bot,
	moderation::{Action, DirectMessage, ModerationError, Request, TIMES, timeout_until, times_of, timestamp},
	render::{lockdown::ENDED, moderation as render},
};

/// How often to look for actions to end.
const TICK: StdDuration = StdDuration::from_secs(5);
/// How many to start at once.
const BATCH: i64 = 50;
/// How many can run at once.
const MAXIMUM_RUNNING: usize = 500;
/// How long Discord may take to send the guilds after a start.
const STARTING: StdDuration = StdDuration::from_secs(600);
/// How long to wait for a moderator to change what keeps an action from ending.
/// The case stays open until then.
const LONGEST_WAIT: Duration = Duration::HOUR;
/// How long to try often to find out whether something happened. After that,
/// Skyra only keeps asking about what she has to end.
const LONGEST_DOUBT: Duration = Duration::WEEK;

/// Runs until it is dropped.
pub async fn run(bot: Arc<Bot>) {
	let started = Instant::now();
	let is_starting = move || started.elapsed() < STARTING;
	let now = OffsetDateTime::now_utc;
	tokio::join!(
		run_due(
			Arc::clone(&bot),
			"could not read the timed actions",
			|row: &ScheduleRow| row.id,
			move |bot: Arc<Bot>, limit| async move { bot.database.due_moderation_tasks(now(), limit).await },
			move |bot, row| async move {
				let id = row.id;
				if let Err(error) = bot.end(row, is_starting()).await {
					tracing::error!(row = id, %error, "could not update a timed action");
				}
			},
		),
		run_due(
			Arc::clone(&bot),
			"could not read the lockdowns",
			|lockdown: &SavedLockdown| lockdown.id,
			move |bot: Arc<Bot>, limit| async move { bot.database.due_lockdowns(now(), limit).await },
			move |bot, lockdown| async move {
				let id = lockdown.id;
				if let Err(error) = bot.end_lockdown(lockdown, is_starting(), ENDED).await {
					tracing::error!(row = id, %error, "could not update a lockdown");
				}
			},
		),
		run_due(
			Arc::clone(&bot),
			"could not read the interrupted actions",
			|action: &UnfinishedAction| (action.guild_id, action.user_id, action.created_at),
			move |bot: Arc<Bot>, limit| async move { bot.database.interrupted_actions(now(), limit).await },
			|bot, action| async move { bot.look_into(&action).await },
		),
	);
}

/// Reads what is due again and again, and runs it without waiting for what is
/// still running.
async fn run_due<T, K, R, F>(
	bot: Arc<Bot>,
	problem: &'static str,
	key: impl Fn(&T) -> K,
	read: impl Fn(Arc<Bot>, i64) -> R,
	run: impl Fn(Arc<Bot>, T) -> F,
) where
	K: Eq + Hash + Clone + Send + 'static,
	R: Future<Output = aether_db::Result<Vec<T>>>,
	F: Future<Output = ()> + Send + 'static,
{
	let mut tick = interval(TICK);
	tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
	let (mut tasks, mut running) = (JoinSet::new(), HashSet::new());
	// What the last rounds started. If it is due again, that did not work.
	let mut seen = HashSet::new();
	loop {
		tick.tick().await;
		while let Some(done) = tasks.try_join_next() {
			running.remove(&done.expect("ending something does not panic"));
		}
		if running.len() >= MAXIMUM_RUNNING {
			continue;
		}
		// What is running may still be due.
		let limit = BATCH + i64::try_from(running.len()).unwrap_or(0);
		match read(Arc::clone(&bot), limit).await {
			Ok(due) => {
				let mut started = HashSet::new();
				let mut has_new = false;
				for item in due {
					let key = key(&item);
					if running.insert(key.clone()) {
						has_new |= !seen.contains(&key);
						started.insert(key.clone());
						let task = run(Arc::clone(&bot), item);
						tasks.spawn(async move {
							task.await;
							key
						});
					}
				}
				// There may be more, such as those of guilds that Skyra left.
				if has_new && started.len() >= BATCH as usize {
					tick.reset_after(StdDuration::from_millis(100));
					seen.extend(started);
				} else {
					seen = started;
				}
			}
			Err(error) => tracing::error!(%error, "{problem}"),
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
		let Some(end) = case.expires_at().filter(|_| case.is_open()) else {
			return self.database.delete_task(row.id).await;
		};

		match self.store.read(case.guild_id, |guild| guild.available) {
			Some(true) => {}
			None if !is_starting => return self.database.postpone_task(row.id, now + LONGEST_WAIT).await,
			_ => return self.database.postpone_task(row.id, now + Duration::minutes(1)).await,
		}
		if case.kind == Some(CaseKind::Timeout) && end > now {
			return self.renew_timeout(row.id, &case).await;
		}
		// Discord ended the timeout by itself.
		let Some(request) = self.end_request(&case).await? else {
			return self.complete(row.id, &case).await;
		};
		match self.moderate(request).await {
			// Saving the new case completed the old one.
			Ok(_) => Ok(()),
			// Someone changed the duration, which made a new row.
			Err(ModerationError::NotDue) => Ok(()),
			// There is nothing left to end.
			Err(
				ModerationError::NotActive
				| ModerationError::NotMember
				| ModerationError::RoleNotConfigured
				| ModerationError::RoleManaged,
			) => self.complete(row.id, &case).await,
			Err(error) => {
				tracing::warn!(guild = %case.guild_id, case = case.id, %error, "could not end a timed action");
				let wait = if error.is_outage() {
					Duration::MINUTE
				} else {
					(now - end).clamp(Duration::seconds(30), LONGEST_WAIT)
				};
				self.database.postpone_task(row.id, now + wait).await
			}
		}
	}

	/// `None` when Skyra has nothing to do at the end of the case.
	async fn end_request(&self, case: &Case) -> aether_db::Result<Option<Request>> {
		let action = case
			.kind
			.filter(|kind| *kind != CaseKind::Timeout && kind.end_task().is_some())
			.and_then(|kind| Action::of(kind, true, case.extra_data.as_ref()));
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
			ends: Some(case.id),
			duration: None,
			reason: case.duration.map(render::expired),
			evidence: None,
			message: if settings.messages_moderation_dm { DirectMessage::Anonymous } else { DirectMessage::None },
		}))
	}

	/// Sets a timeout again that lasts longer than Discord allows.
	async fn renew_timeout(&self, row: i32, case: &Case) -> aether_db::Result<()> {
		let Some(user) = case.user_id else {
			return self.database.delete_task(row).await;
		};
		let _lock = self.targets.lock(case.guild_id, user).await;
		// Someone may have lifted it before the lock.
		let case = self.database.case(case.guild_id, case.id).await?.filter(Case::is_open);
		let Some((case, end)) = case.and_then(|case| case.expires_at().map(|end| (case, end))) else {
			return self.database.delete_task(row).await;
		};
		let now = OffsetDateTime::now_utc();
		if end <= now {
			return Ok(());
		}

		let renewed = match self.own_timeout(&case, user).await {
			Ok(None) => return self.complete(row, &case).await,
			Ok(Some(current)) => self.set_timeout_again(&case, user, current, end - now).await,
			Err(error) => Err(error),
		};
		let next = match renewed {
			Ok(()) => case.next_run(now).unwrap_or(end),
			// They may come back, or Skyra may get the permission again.
			Err(error) => {
				tracing::debug!(guild = %case.guild_id, case = case.id, %error, "could not renew a timeout");
				end.min(now + Duration::HOUR)
			}
		};
		self.database.postpone_task(row, next).await
	}

	/// When the timeout that Skyra set ends or ended, or `None` if someone else
	/// lifted or changed it.
	async fn own_timeout(&self, case: &Case, user: Id<UserMarker>) -> Result<Option<i64>, ModerationError> {
		let member = self.member(case.guild_id, user).await?.ok_or(ModerationError::NotMember)?;
		let times = times_of(case.extra_data.as_ref());
		if let Some(until) = member.communication_disabled_until {
			return Ok(Some(until.as_secs()).filter(|until| times.is_empty() || times.contains(until)));
		}
		let now = OffsetDateTime::now_utc().unix_timestamp();
		let past = times.into_iter().filter(|time| *time <= now).max();
		let (Some(past), Some(start)) = (past, case.created_at) else { return Ok(None) };
		// It ran out while Skyra was offline, or someone lifted it before that.
		let kind = AuditLogEventType::MemberUpdate;
		let is_changed = self.is_in_audit_log(case.guild_id, user, kind, start, |entry| {
			entry.user_id != Some(self.me) && entry.has("communication_disabled_until")
		});
		let is_changed = is_changed.await?;
		Ok((is_changed != Some(true)).then_some(past))
	}

	async fn set_timeout_again(
		&self,
		case: &Case,
		user: Id<UserMarker>,
		current: i64,
		rest: Duration,
	) -> Result<(), ModerationError> {
		let until = timeout_until(rest);
		let mut data = case.extra_data.clone().unwrap_or_else(|| json!({}));
		// It may stay the current one if this is interrupted.
		data[TIMES] = json!([current, until]);
		self.database.set_case_data(case, &data).await?;
		let reason = render::audit_reason(CaseKind::Timeout, false, case.reason.as_deref());
		let request = self.http.update_guild_member(case.guild_id, user);
		request.communication_disabled_until(Some(timestamp(until))).reason(&reason).await?;
		data[TIMES] = json!([until]);
		Ok(self.database.set_case_data(case, &data).await?)
	}

	/// Tries to complete what was interrupted, and waits longer each time.
	async fn look_into(self: &Arc<Self>, action: &UnfinishedAction) {
		let UnfinishedAction { guild_id: guild, user_id: user, created_at, .. } = *action;
		let _lock = self.targets.lock(guild, user).await;
		// Another action may have completed it before the lock.
		let error = match self.database.unfinished_actions(guild, user).await {
			Ok(actions) if !actions.contains(action) => return,
			Ok(_) => match self.finish_interrupted(action).await {
				Ok(()) => return,
				Err(error) => error,
			},
			Err(error) => error.into(),
		};
		tracing::warn!(%guild, %error, "could not complete an interrupted action");
		let now = OffsetDateTime::now_utc();
		let age = now - created_at;
		let result = if age <= LONGEST_DOUBT {
			let wait = age.clamp(Duration::MINUTE, LONGEST_WAIT);
			self.database.postpone_action(action, now + wait).await
		} else if action.data.has_end() {
			self.database.postpone_action(action, now + Duration::DAY).await
		} else {
			self.database.forget_action(action).await
		};
		if let Err(error) = result {
			tracing::error!(%guild, %error, "could not update an interrupted action");
		}
	}

	async fn complete(&self, row: i32, case: &Case) -> aether_db::Result<()> {
		match self.database.close_case(case.guild_id, case.id, CaseFlags::COMPLETED).await {
			Ok(_) => Ok(()),
			Err(CaseError::Database(error)) => Err(error),
			Err(_) => self.database.delete_task(row).await,
		}
	}
}
