//! Renames the members whose names put them at the top of the member list.

use std::time::Duration;

use tokio::time::Instant;
use twilight_http::request::AuditLogReason;
use twilight_model::{
	application::command::Command,
	guild::{Member, Permissions, audit_log::AuditLogEventType},
};

use super::{Answer, Failure, Invocation, Result, guild_command};
use crate::render::{commands::not_ready, shorten, tools as render};

/// How often to say how far it is.
const REPORT: Duration = Duration::from_secs(10);
/// How long Discord accepts an answer.
const ANSWER: Duration = Duration::from_secs(890);
/// What the new names start with. It is below every letter.
const MARK: &str = "🠷";
const MAXIMUM_NAME: usize = 32;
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
		let members = members.into_iter().filter_map(|member| Some((new_name(&member)?, member)));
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
	let (mut renamed, mut failed, mut reported) = (0, 0, Instant::now());
	for (name, id) in &hoisting {
		// The process is stopping.
		if bot.tasks.is_closed() {
			failed = hoisting.len() - renamed;
			break;
		}
		bot.on_behalf(guild, AuditLogEventType::MemberUpdate, id.get(), invocation.user.id);
		match bot.http.update_guild_member(guild, *id).nick(Some(name)).reason(&reason).await {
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
	}
	if started.elapsed() > ANSWER {
		return Ok(());
	}
	invocation.answer(Answer::text(render::dehoisted(renamed, failed, above))).await
}

/// `None` when the shown name does not start with a special character.
fn new_name(member: &Member) -> Option<String> {
	let user = &member.user;
	let name = member.nick.as_ref().or(user.global_name.as_ref()).unwrap_or(&user.name);
	let first = name.chars().next().filter(|first| *first < 'A' && !first.is_ascii_digit())?;
	Some(shorten(&format!("{MARK}{}", &name[first.len_utf8()..]), MAXIMUM_NAME))
}

#[test]
fn moves_names_down() {
	let name = |nick: &str| {
		let user = serde_json::json!({ "id": "1", "username": "!user", "discriminator": "0", "avatar": null });
		let member = serde_json::json!({ "user": user, "nick": nick, "roles": [], "joined_at": null, "deaf": false, "mute": false, "flags": 0 });
		new_name(&serde_json::from_value(member).unwrap())
	};
	assert_eq!(name("!Moss").as_deref(), Some("🠷Moss"));
	assert_eq!(name("Moss"), None);
	assert_eq!(name("1Moss"), None);
	assert_eq!(name("Éire"), None);
	assert_eq!(name(&"!".repeat(32)).map(|name| name.encode_utf16().count()), Some(32));
}
