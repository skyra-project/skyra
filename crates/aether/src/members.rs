//! What Skyra does when someone joins, and when someone else gives a role.

use std::{sync::Arc, time::Duration};

use aether_db::GuildSettings;
use twilight_http::request::AuditLogReason;
use twilight_model::{
	gateway::payload::incoming::MemberAdd,
	guild::{
		Member, Permissions,
		audit_log::{AuditLogChange, AuditLogEntry},
	},
	id::{
		Id,
		marker::{GuildMarker, RoleMarker, UserMarker},
	},
};

use crate::{bot::Bot, moderation::ModerationError, names, render::roles as render};

type GuildId = Id<GuildMarker>;
type RoleId = Id<RoleMarker>;
type UserId = Id<UserMarker>;

type Result<T, E = ModerationError> = std::result::Result<T, E>;

impl Bot {
	/// Continues the punishments of a new member and gives the first role, on
	/// other tasks.
	pub fn welcome(self: &Arc<Self>, event: &MemberAdd) {
		let (guild, user, is_bot) = (event.guild_id, event.member.user.id, event.member.user.bot);
		self.keep_trying(guild, "could not continue the punishments of a member", move |bot| async move {
			bot.welcome_back(guild, user).await
		});
		if !is_bot && self.settings.cached(guild).is_none_or(|settings| new_name(&settings, &event.member).is_some()) {
			let member = event.member.clone();
			self.keep_trying(guild, "could not change the name of a new member", move |bot| {
				let member = member.clone();
				async move { bot.rename(guild, &member).await }
			});
		}
		let has_first_role = |settings: &GuildSettings| first_role(settings, is_bot).is_some();
		if self.settings.cached(guild).is_none_or(|settings| has_first_role(&settings)) {
			self.keep_trying(guild, "could not give the first role", move |bot| async move {
				bot.give_first_role(guild, user, is_bot).await
			});
		}
	}

	/// Tries again a few times while Discord or the database do not answer.
	fn keep_trying<F>(
		self: &Arc<Self>,
		guild: GuildId,
		problem: &'static str,
		attempt: impl Fn(Arc<Self>) -> F + Send + 'static,
	) where
		F: Future<Output = Result<()>> + Send + 'static,
	{
		let bot = Arc::clone(self);
		tokio::spawn(async move {
			for wait in [5, 60, 600, 0] {
				// A stopping process waits for an attempt, but not for the next one.
				let attempt = bot.tasks.spawn(attempt(Arc::clone(&bot)));
				match attempt.await.expect("welcoming someone does not panic") {
					// They left again.
					Ok(()) | Err(ModerationError::NotMember) => return,
					Err(error) => {
						tracing::warn!(%guild, %error, problem);
						if !error.is_outage() {
							return;
						}
					}
				}
				tokio::time::sleep(Duration::from_secs(wait)).await;
			}
		});
	}

	/// Gives a new member a nickname if the server does not want their name.
	async fn rename(&self, guild: GuildId, member: &Member) -> Result<()> {
		let settings = self.settings.get(guild).await?;
		if new_name(&settings, member).is_none() || !self.has_permission(guild, Permissions::MANAGE_NICKNAMES) {
			return Ok(());
		}
		let user = member.user.id;
		let _lock = self.targets.lock(guild, user).await;
		// A moderator may have been faster.
		let Some(member) = self.member(guild, user).await? else { return Ok(()) };
		if let Some(name) = new_name(&settings, &member) {
			let request = self.http.update_guild_member(guild, user).nick(Some(&name));
			request.reason(render::NEW_NAME).await?;
		}
		Ok(())
	}

	async fn give_first_role(&self, guild: GuildId, user: UserId, is_bot: bool) -> Result<()> {
		let settings = self.settings.get(guild).await?;
		let Some(role) = first_role(&settings, is_bot) else { return Ok(()) };
		// A muted member only gets the muted role.
		let is_muted = settings.roles_muted.is_some_and(|muted| {
			settings.sticky_roles.iter().any(|sticky| sticky.user == user && sticky.roles.contains(&muted))
		});
		if is_muted || !self.has_permission(guild, Permissions::MANAGE_ROLES) {
			return Ok(());
		}
		self.check_role(guild, role)?;
		let _lock = self.targets.lock(guild, user).await;
		self.set_role(guild, user, role, true, render::FIRST_ROLE).await
	}

	/// Takes the other roles of a set from a member who was given one of them,
	/// on another task.
	pub fn role_given(self: &Arc<Self>, guild: GuildId, user: UserId, entry: &AuditLogEntry) {
		if self.settings.cached(guild).is_some_and(|settings| settings.roles_unique_role_sets.is_empty()) {
			return;
		}
		let added = entry.changes.iter().flat_map(|change| match change {
			AuditLogChange::RoleAdded { new, .. } => &**new,
			_ => &[],
		});
		let added = added.map(|role| role.id).collect::<Vec<_>>();
		if added.is_empty() {
			return;
		}
		let bot = Arc::clone(self);
		self.tasks.spawn(async move {
			match bot.keep_one_of_each_set(guild, user, &added).await {
				Ok(()) | Err(ModerationError::NotMember) => {}
				Err(error) => tracing::warn!(%guild, %error, "could not take the other roles of a set"),
			}
		});
	}

	async fn keep_one_of_each_set(&self, guild: GuildId, user: UserId, added: &[RoleId]) -> Result<()> {
		let settings = self.settings.get(guild).await?;
		let sets = &settings.roles_unique_role_sets;
		if !sets.iter().any(|set| added.iter().any(|role| set.roles.contains(role))) {
			return Ok(());
		}

		let _lock = self.targets.lock(guild, user).await;
		// The entry may be older than another change.
		let Some(member) = self.member(guild, user).await? else { return Ok(()) };
		let mut roles = member.roles;
		let mut taken = Vec::new();
		for role in added {
			for set in sets.iter().filter(|set| set.roles.contains(role)) {
				if roles.contains(role) {
					taken.extend(roles.extract_if(.., |other| *other != *role && set.roles.contains(other)));
				}
			}
		}
		for role in taken {
			self.set_role(guild, user, role, false, render::ONE_OF_SET).await?;
		}
		Ok(())
	}
}

/// The nickname that a new member needs. One that somebody chose stays.
fn new_name(settings: &GuildSettings, member: &Member) -> Option<String> {
	if member.nick.is_some() {
		return None;
	}
	let shown = names::shown(member);
	let cleaned = settings.names_clean.then(|| names::clean(shown, &member.user.name)).flatten();
	let lowered = settings.names_dehoist.then(|| names::lower(cleaned.as_deref().unwrap_or(shown))).flatten();
	lowered.or(cleaned)
}

/// The role that new members get.
pub fn first_role(settings: &GuildSettings, is_bot: bool) -> Option<RoleId> {
	settings.roles_initial.or(if is_bot { settings.roles_initial_bots } else { settings.roles_initial_humans })
}
