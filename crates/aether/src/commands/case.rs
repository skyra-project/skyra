//! `/case`, which shows and changes what was done before.

use aether_db::{Case, CaseError, CaseFilter, CaseFlags, CaseKind};
use anyhow::Context;
use time::Duration;
use tokio::sync::OwnedMutexGuard;
use twilight_model::{
	application::command::Command,
	channel::message::Component,
	guild::Permissions,
	id::{Id, marker::UserMarker},
};
use twilight_util::builder::command::{BooleanBuilder, IntegerBuilder, StringBuilder, SubCommandBuilder, UserBuilder};

use super::{Answer, Failure, Invocation, Options, Result, guild_command};
use crate::render::{
	commands::{self as render, CaseList},
	moderation as render_moderation,
};

const PAGE: i64 = 5;

pub fn definition() -> Command {
	let case = || IntegerBuilder::new("case", "The number of the moderation case.").min_value(0).required(true);
	let show = || BooleanBuilder::new("show", "Whether or not to show the response publicly.");
	let kinds = CaseKind::ALL.map(|kind| (render_moderation::title(kind, false, false), kind as i64));
	guild_command("case", "Manage or view moderation cases.", Permissions::MANAGE_GUILD)
		.option(
			SubCommandBuilder::new("view", "Retrieve a moderation case's information.").option(case()).option(show()),
		)
		.option(
			SubCommandBuilder::new("list", "List the moderation cases.")
				.option(UserBuilder::new("user", "The user to filter the moderation cases by."))
				.option(BooleanBuilder::new("overview", "Whether or not to show the overview of the moderation cases."))
				.option(show())
				.option(IntegerBuilder::new("type", "The type to filter the moderation cases by.").choices(kinds))
				.option(BooleanBuilder::new(
					"pending-only",
					"Whether or not to show only the pending moderation cases.",
				)),
		)
		.option(
			SubCommandBuilder::new("edit", "Edit a moderation case.")
				.option(case())
				.option(StringBuilder::new("reason", "The new reason for the moderation case.").max_length(200))
				.option(StringBuilder::new("duration", "The new duration for the moderation case.").max_length(50)),
		)
		.option(SubCommandBuilder::new("archive", "Archive a moderation case.").option(case()))
		.option(SubCommandBuilder::new("delete", "Delete a moderation case.").option(case()))
		.build()
}

pub async fn run(invocation: &mut Invocation, options: &Options) -> Result {
	let show = options.boolean("show").unwrap_or(false);
	let id = || options.integer("case").context("a required option is missing");
	let answer = match options.subcommand.as_deref() {
		Some("view") => {
			let case = invocation.case(id()?).await?;
			let show = show && case.kind != Some(CaseKind::Note);
			invocation.defer(show).await?;
			Answer::card(invocation.view(&case).await).public(show)
		}
		Some("list") => {
			let kind = options.integer("type").and_then(|kind| CaseKind::from_i16(kind.try_into().ok()?));
			let user = options.user("user");
			let show = show && kind != Some(CaseKind::Note);
			let filter = CaseFilter {
				user: user.map(|user| user.id),
				kind,
				is_pending: options.boolean("pending-only").unwrap_or(false),
				without_notes: show,
			};
			let page = if options.boolean("overview").unwrap_or(false) { None } else { Some(0) };
			let name = user.map(|user| user.name.clone());
			Answer::card(invocation.list(filter, name, page).await?).public(show)
		}
		Some("edit") => Answer::text(invocation.edit(id()?, options).await?),
		Some("archive") => Answer::text(invocation.close(id()?, false).await?),
		Some("delete") => Answer::text(invocation.close(id()?, true).await?),
		_ => return Err(anyhow::anyhow!("/case has an unknown subcommand").into()),
	};
	invocation.answer(answer).await
}

/// `id` is what `render` put in the button, without `case:`.
pub async fn press(invocation: &mut Invocation, id: &str, values: &[String]) -> Result {
	let mut parts = id.split(':');
	let mut next = || parts.next().context("a button has an incomplete ID");
	let kind = next()?;
	if next()?.parse::<Id<UserMarker>>()? != invocation.user.id {
		return Err(Failure::Told(render::not_yours()));
	}
	match kind {
		"open" => {
			let id = values.first().context("a menu has no choice")?.parse()?;
			let case = invocation.case(id).await?;
			invocation.defer(false).await?;
			let card = invocation.view(&case).await;
			invocation.answer(Answer::card(card)).await
		}
		"list" => {
			let page = next()?.parse::<i64>()?;
			let filter = CaseFilter {
				user: Id::new_checked(next()?.parse()?),
				kind: CaseKind::from_i16(next()?.parse()?),
				is_pending: next()? == "1",
				without_notes: next()? == "1",
			};
			invocation.defer_update().await?;
			let name = match filter.user {
				Some(user) => Some(invocation.bot.username(Some(user)).await),
				None => None,
			};
			let card = invocation.list(filter, name, Some(page)).await?;
			invocation.answer(Answer::card(card)).await
		}
		_ => Err(Failure::Told(render::expired())),
	}
}

fn failed(id: i64) -> impl FnOnce(CaseError) -> Failure {
	move |error| match render::case_failed(id, &error) {
		Some(text) => Failure::Told(text),
		None => error.into(),
	}
}

impl Invocation {
	pub(super) async fn case(&self, id: i64) -> Result<Case> {
		let case = match i32::try_from(id) {
			Ok(id) => self.bot.database.case(self.guild()?, id).await?,
			Err(_) => None,
		};
		// Someone who may not read notes is not told that there is one.
		let case = case.filter(|case| case.kind != Some(CaseKind::Note) || self.can_read_notes());
		case.ok_or_else(|| failed(id)(CaseError::NotFound))
	}

	/// A server can let anyone use the commands, but notes stay with moderators.
	pub(super) fn can_read_notes(&self) -> bool {
		self.permissions.intersects(Permissions::MODERATE_MEMBERS | Permissions::ADMINISTRATOR)
	}

	/// Waits until nothing ends or lifts the case's action.
	async fn lock(&self, case: &Case) -> Option<OwnedMutexGuard<()>> {
		Some(self.bot.targets.lock(case.guild_id, case.user_id?).await)
	}

	async fn view(&self, case: &Case) -> Vec<Component> {
		render_moderation::view(case, &self.bot.username(case.user_id).await)
	}

	/// Without a page, only the counts.
	pub(super) async fn list(
		&self,
		mut filter: CaseFilter,
		user: Option<String>,
		page: Option<i64>,
	) -> Result<Vec<Component>> {
		let guild = self.guild()?;
		filter.without_notes |= !self.can_read_notes();
		let counts = self.bot.database.count_cases(guild, filter).await?;
		let total = counts.iter().map(|(_, count)| count).sum::<i64>();
		let pages = (total + PAGE - 1) / PAGE;
		// Cases may have been deleted since the last page.
		let page = page.map(|page| page.min(pages - 1).max(0));
		let cases = match page {
			Some(page) => self.bot.database.cases(guild, filter, PAGE, page * PAGE).await?,
			None => vec![],
		};
		Ok(render::case_list(&CaseList {
			user: user.as_deref(),
			filter,
			counts: &counts,
			cases: &cases,
			page: page.unwrap_or(0),
			pages,
			owner: self.user.id,
		}))
	}

	async fn edit(&mut self, id: i64, options: &Options) -> Result<String> {
		let reason = options.string("reason");
		// Zero makes it permanent.
		let duration = options.duration("duration", Duration::ZERO, Duration::days(365))?;
		if reason.is_none() && duration.is_none() {
			return Err(Failure::Told(render::nothing_to_edit()));
		}
		let mut case = self.case(id).await?;
		if case.kind == Some(CaseKind::Note) && case.moderator_id != self.user.id {
			return Err(Failure::Told(render::not_your_note()));
		}
		self.defer(false).await?;
		let _lock = self.lock(&case).await;
		let database = &self.bot.database;
		if let Some(duration) = duration {
			case = database.edit_case_duration(case.guild_id, case.id, Some(duration)).await.map_err(failed(id))?;
		}
		if let Some(reason) = reason {
			case = database.edit_case_reason(case.guild_id, case.id, Some(reason)).await.map_err(failed(id))?;
		}
		let number = case.id;
		if !case.flags.contains(CaseFlags::ARCHIVED) {
			let bot = std::sync::Arc::clone(&self.bot);
			self.bot.tasks.spawn(async move { bot.update_log(case).await });
		}
		Ok(render::case_edited(number))
	}

	async fn close(&mut self, id: i64, delete: bool) -> Result<String> {
		let case = self.case(id).await?;
		self.defer(false).await?;
		let _lock = self.lock(&case).await;
		let database = &self.bot.database;
		if delete {
			database.delete_case(case.guild_id, case.id).await.map_err(failed(id))?;
		} else {
			database.close_case(case.guild_id, case.id, CaseFlags::ARCHIVED).await.map_err(failed(id))?;
		}
		Ok(render::case_closed(case.id, delete, case.duration.is_some() && case.is_open()))
	}
}
