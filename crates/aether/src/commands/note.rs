//! `/note`, for what moderators want to remember about a user. The user is never
//! told, and no answer about a note is public.

use aether_db::{CaseFilter, CaseKind, NewCase};
use anyhow::Context;
use time::OffsetDateTime;
use twilight_model::{application::command::Command, guild::Permissions};
use twilight_util::builder::command::{IntegerBuilder, StringBuilder, SubCommandBuilder, UserBuilder};

use super::{Answer, Failure, Invocation, Options, Result, guild_command};
use crate::render::commands as render;

pub fn definition() -> Command {
	guild_command("note", "Keep notes about users, which only moderators can see.", Permissions::MODERATE_MEMBERS)
		.option(
			SubCommandBuilder::new("add", "Add a note to a user. They are not told.")
				.option(UserBuilder::new("user", "The user the note is about.").required(true))
				.option(StringBuilder::new("text", "What to remember.").max_length(500).required(true)),
		)
		.option(
			SubCommandBuilder::new("list", "Read the notes about a user.")
				.option(UserBuilder::new("user", "The user the notes are about.").required(true)),
		)
		.option(
			SubCommandBuilder::new("remove", "Remove one of your notes.")
				.option(IntegerBuilder::new("note", "The number of the note.").min_value(0).required(true)),
		)
		.build()
}

pub async fn run(invocation: &mut Invocation, options: &Options) -> Result {
	if !invocation.can_read_notes() {
		return Err(Failure::Told(render::notes_are_for_moderators()));
	}
	let guild = invocation.guild()?;
	let user = || options.user("user").context("a required option is missing");
	let answer = match options.subcommand.as_deref() {
		Some("add") => {
			let user = user()?;
			let text = options.string("text").map(str::trim).filter(|text| !text.is_empty());
			let text = text.ok_or_else(|| Failure::Told(render::empty_note()))?;
			let created = invocation.bot.database.create_case(NewCase {
				guild_id: guild,
				user_id: user.id,
				moderator_id: invocation.user.id,
				kind: CaseKind::Note,
				created_at: OffsetDateTime::now_utc(),
				undo: false,
				ends: None,
				duration: None,
				reason: Some(text),
				extra_data: None,
				completes: None,
			});
			Answer::text(render::note_added(&user.name, created.await?.case.id))
		}
		Some("list") => {
			let user = user()?;
			let filter = CaseFilter { user: Some(user.id), kind: Some(CaseKind::Note), ..CaseFilter::default() };
			Answer::card(invocation.list(filter, Some(user.name.clone()), Some(0)).await?)
		}
		Some("remove") => {
			let id = options.integer("note").context("a required option is missing")?;
			let none = || Failure::Told(render::no_such_note(id));
			let number = i32::try_from(id).map_err(|_| none())?;
			let note = invocation.bot.database.case(guild, number).await?;
			let note = note.filter(|case| case.kind == Some(CaseKind::Note) && case.moderator_id == invocation.user.id);
			let note = note.ok_or_else(none)?;
			invocation.bot.database.delete_case(guild, note.id).await.map_err(anyhow::Error::from)?;
			Answer::text(render::note_removed(id))
		}
		_ => return Err(anyhow::anyhow!("/note has an unknown subcommand").into()),
	};
	invocation.answer(answer).await
}
