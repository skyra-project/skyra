//! Deletes what is saved about a server 30 days after Skyra was removed from it.

use std::{collections::HashSet, sync::Arc, time::Duration as StdDuration};

use anyhow::{Result, bail};
use time::{Duration, OffsetDateTime};
use tokio::time::sleep;
use twilight_model::id::{Id, marker::GuildMarker};

use crate::{bot::Bot, moderation::error_code};

const KEPT: Duration = Duration::days(30);
/// How often to look whether it is time.
const TICK: StdDuration = StdDuration::from_secs(60);
/// More than these at once may mean that something is wrong, so a person has to
/// confirm them.
const UNCONFIRMED: usize = 100;
/// How many to delete at once, so that a mistake is noticed before everything
/// is gone.
const LIMIT: usize = 2000;
/// When this many fail in one run, it is an outage.
const MAXIMUM_FAILURES: usize = 10;

/// Runs until it is dropped. The removals recorded before `confirmed_before`
/// are confirmed.
pub async fn run(bot: Arc<Bot>, confirmed_before: Option<OffsetDateTime>) {
	loop {
		sleep(TICK).await;
		let now = OffsetDateTime::now_utc();
		match bot.database.next_cleanup(now + Duration::HOUR).await {
			// Until every shard has said which guilds it has, any could be missing.
			Ok(time) if time <= now && bot.is_connected() => {}
			Ok(_) => continue,
			Err(error) => {
				tracing::error!(%error, "could not read when to delete old data");
				continue;
			}
		}
		let wait = match bot.clean_up(confirmed_before).await {
			Ok(()) => Duration::DAY,
			Err(error) => {
				tracing::error!(error = format!("{error:#}"), "could not delete the data of old servers");
				Duration::hours(6)
			}
		};
		// Not at the time of the task, as that would be too soon after a late run.
		if let Err(error) = bot.database.postpone_cleanup(OffsetDateTime::now_utc() + wait).await {
			tracing::error!(%error, "could not save when to delete old data");
		}
	}
}

impl Bot {
	/// A guild only counts as removed while neither the gateway nor Discord's list
	/// has it. An outage is in both.
	async fn clean_up(&self, confirmed_before: Option<OffsetDateTime>) -> Result<()> {
		let now = OffsetDateTime::now_utc();
		let listed = self.listed_guilds().await?;
		let is_present = |guild: &Id<GuildMarker>| listed.contains(guild) || !self.is_missing(*guild);

		let removals = self.database.removals().await?;
		let known = removals.iter().map(|(guild, _)| *guild).collect::<HashSet<_>>();
		let returned = known.iter().copied().filter(is_present).collect::<Vec<_>>();
		self.database.forget_removals(&returned).await?;

		// Skyra may have been offline when she was removed.
		let mut missed = self.database.stored_guilds().await?;
		missed.retain(|guild| !known.contains(guild) && !is_present(guild));
		if !missed.is_empty() {
			self.database.record_removals(&missed, now, false).await?;
			tracing::info!(count = missed.len(), "found servers without Skyra, their data is deleted in 30 days");
		}

		let before = now - KEPT;
		let due = removals.into_iter().filter(|(guild, at)| *at < before && !is_present(guild)).collect::<Vec<_>>();
		let unconfirmed =
			due.iter().filter(|(_, at)| confirmed_before.is_none_or(|confirmed| *at >= confirmed)).count();
		if unconfirmed > UNCONFIRMED {
			bail!(
				"the data of {unconfirmed} servers is due, so none was deleted. If that is expected, set \
				GUILD_CLEANUP_CONFIRM_RECORDED_BEFORE to a time after they were recorded"
			);
		}

		let (mut deleted, mut failed) = (0, 0);
		for (guild, _) in due.into_iter().take(LIMIT) {
			match self.delete_if_gone(guild, before).await {
				Ok(is_deleted) => deleted += usize::from(is_deleted),
				// The others must not wait for it, as the oldest come first every day.
				Err(error) => {
					tracing::warn!(%guild, error = format!("{error:#}"), "could not delete the data of an old server");
					failed += 1;
					if failed >= MAXIMUM_FAILURES {
						bail!("{failed} servers failed, so the rest has to wait. {deleted} were deleted before");
					}
				}
			}
		}
		if deleted > 0 {
			tracing::info!(deleted, failed, "deleted the data of servers without Skyra");
		}
		Ok(())
	}

	async fn delete_if_gone(&self, guild: Id<GuildMarker>, before: OffsetDateTime) -> Result<bool> {
		let is_deleted =
			self.is_gone(guild).await? && self.database.delete_guild(guild, before, || self.is_missing(guild)).await?;
		if is_deleted {
			self.settings.evict(guild);
		}
		Ok(is_deleted)
	}

	async fn listed_guilds(&self) -> Result<HashSet<Id<GuildMarker>>> {
		let mut listed = HashSet::new();
		let mut after = None;
		loop {
			let request = self.http.current_user_guilds().limit(200);
			let request = if let Some(after) = after { request.after(after) } else { request };
			let guilds = request.await?.model().await?;
			// A page can be incomplete, so only an empty one is the last.
			let Some(last) = guilds.iter().map(|guild| guild.id).max() else { return Ok(listed) };
			listed.extend(guilds.iter().map(|guild| guild.id));
			after = Some(last);
		}
	}

	/// Asks Discord once more, as the list may be old by then.
	async fn is_gone(&self, guild: Id<GuildMarker>) -> Result<bool> {
		match self.http.guild(guild).await {
			Ok(_) => Ok(false),
			Err(error) if matches!(error_code(&error), Some(10_004 | 50_001)) => Ok(true),
			Err(error) => Err(error.into()),
		}
	}
}
