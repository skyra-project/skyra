//! Renames the members whose names put them at the top of the member list.

use std::time::Duration;

use tokio::time::Instant;
use twilight_http::request::AuditLogReason;
use twilight_model::{
	application::command::Command,
	guild::{Permissions, audit_log::AuditLogEventType},
};

use super::{Answer, Failure, Invocation, Result, guild_command};
use crate::{
	names,
	render::{commands::not_ready, tools as render},
};

/// How often to say how far it is.
const REPORT: Duration = Duration::from_secs(10);
/// How long Discord accepts an answer.
const ANSWER: Duration = Duration::from_secs(890);
/// How long the names that were read are good for.
const FRESH: Duration = Duration::from_secs(10);
/// The most members that Discord sends at once.
const PAGE: u16 = 1000;

pub fn definition() -> Command {
	let description = "Rename members whose names start with special characters.";
	guild_command("dehoist", description, Permissions::MANAGE_NICKNAMES).build()
}

pub async fn run(invocation: &mut Invocation) -> Result {
	let (bot, guild) = (invocation.bot.clone(), invocation.guild()?);
	if !bot.has_permission(guild, Permissions::MANAGE_NICKNAMES) {
		return Err(Failure::Told(render::needs_manage_nicknames()));
	}
	if !bot.dehoisting.lock().insert(guild) {
		return Err(Failure::Told(render::already_dehoisting()));
	}
	let result = dehoist(invocation).await;
	bot.dehoisting.lock().remove(&guild);
	result
}

async fn dehoist(invocation: &mut Invocation) -> Result {
	let (bot, guild) = (invocation.bot.clone(), invocation.guild()?);
	let started = Instant::now();
	invocation.defer(false).await?;
	invocation.report(render::DEHOISTING).await;

	let (mut hoisting, mut above, mut after) = (Vec::new(), 0, None);
	loop {
		let request = bot.http.guild_members(guild).limit(PAGE);
		let request = if let Some(after) = after { request.after(after) } else { request };
		let members = request.await?.model().await?;
		after = members.iter().map(|member| member.user.id).max();
		let is_last = members.len() < usize::from(PAGE);
		let members = members.into_iter().filter_map(|member| Some((names::lower(names::shown(&member))?, member)));
		let (own, user) = (bot.me, invocation.user.id);
		let sorted = bot.store.read(guild, |guild| {
			let own_roles = guild.me.as_ref().map(|me| &*me.roles).unwrap_or_default();
			members.partition::<Vec<_>, _>(|(_, member)| {
				let id = member.user.id;
				id != guild.meta.owner_id
					&& (id == own || guild.outranks(own_roles, &member.roles))
					&& (user == guild.meta.owner_id || guild.outranks(&invocation.roles, &member.roles))
			})
		});
		let (below, others) = sorted.ok_or_else(|| Failure::Told(not_ready()))?;
		hoisting.extend(below.into_iter().map(|(name, member)| (name, member.user.id)));
		above += others.len();
		if is_last {
			break;
		}
	}

	let reason = render::reason("Name moved down", &invocation.user);
	let (mut renamed, mut failed, mut left, mut reported) = (0, 0, 0, Instant::now());
	let (read_at, mut is_answered) = (Instant::now(), false);
	for (index, (name, id)) in hoisting.iter().enumerate() {
		// The process is stopping.
		if bot.tasks.is_closed() {
			left = hoisting.len() - index;
			break;
		}
		let mut name = name.clone();
		if read_at.elapsed() > FRESH {
			// They may have another name by now, or be gone.
			let Ok(member) = bot.member(guild, *id).await else {
				failed += 1;
				continue;
			};
			match member.and_then(|member| names::lower(names::shown(&member))) {
				Some(current) => name = current,
				None => continue,
			}
		}
		bot.on_behalf(guild, AuditLogEventType::MemberUpdate, id.get(), invocation.user.id);
		match bot.http.update_guild_member(guild, *id).nick(Some(&name)).reason(&reason).await {
			Ok(_) => renamed += 1,
			Err(error) => {
				tracing::debug!(%guild, %error, "could not rename a member");
				failed += 1;
			}
		}
		if reported.elapsed() > REPORT && started.elapsed() < ANSWER {
			invocation.report(&render::dehoisting(renamed, hoisting.len())).await;
			reported = Instant::now();
		}
		if !is_answered && started.elapsed() >= ANSWER {
			is_answered = true;
			let answer = invocation.answer(Answer::text(render::still_dehoisting(renamed, hoisting.len()))).await;
			if answer.is_err() {
				tracing::warn!(%guild, "could not say that the members are still being renamed");
			}
		}
	}
	if is_answered {
		tracing::info!(%guild, renamed, failed, left, "renamed the members of a guild");
		return Ok(());
	}
	invocation.answer(Answer::text(render::dehoisted(renamed, failed, left, above))).await
}
