//! The commands of the automod filters.

use aether_automod::is_same_word;
use aether_db::settings::{Key, Problem};
use serde_json::Value;
use time::Duration;
use twilight_model::{application::command::Command, guild::Permissions};
use twilight_util::builder::command::{BooleanBuilder, IntegerBuilder, StringBuilder, SubCommandBuilder};

use super::{Answer, Choice, Failure, Invocation, Result, conf, guild_command, options::Options};
use crate::{
	render::{
		automod as render,
		settings::{HARD_ACTIONS, invalid, needs_duration},
	},
	settings::{self, ChangeError, Editor},
};

/// A filter with a command.
struct Filter {
	/// In the name of the command.
	name: &'static str,
	/// In the names of the settings.
	key: &'static str,
	title: &'static str,
	/// What the command manages.
	what: &'static str,
}

const FILTERS: [Filter; 10] = [
	Filter { name: "attachments", key: "attachments", title: "Attachment filter", what: "attachments" },
	Filter { name: "capitals", key: "capitals", title: "Capitals filter", what: "messages in capitals" },
	Filter { name: "emojis", key: "emojis", title: "Emoji filter", what: "messages with many emojis" },
	Filter { name: "invites", key: "invites", title: "Invite filter", what: "invites to other servers" },
	Filter { name: "links", key: "links", title: "Link filter", what: "links" },
	Filter { name: "newlines", key: "newlines", title: "Line filter", what: "messages with many lines" },
	Filter { name: "reactions", key: "reactions", title: "Reaction filter", what: "blocked reactions" },
	Filter { name: "spam", key: "messages", title: "Spam filter", what: "repeated messages" },
	Filter { name: "spoilers", key: "spoilers", title: "Spoiler filter", what: "messages with many spoilers" },
	Filter { name: "words", key: "filter", title: "Word filter", what: "blocked words" },
];

/// The bits of what automod does with a message.
const ACTIONS: [(&str, i64); 3] = [("delete", 1), ("log", 2), ("alert", 4)];
/// The punishments in the menu, by their number in the settings.
const PUNISHMENTS: [(&str, usize); 6] =
	[("Warning", 1), ("Timeout", 6), ("Mute", 3), ("Kick", 2), ("Softban", 4), ("Ban", 5)];
/// The settings that a menu resets, with the end of their name.
const RESETS: [(&str, &str, &str); 8] = [
	("Enabled", "enabled", "enabled"),
	("Alert Messages", "alert", "soft-action"),
	("Post Moderation Logs", "log", "soft-action"),
	("Message Deletions", "delete", "soft-action"),
	("Punishment", "punishment", "hard-action"),
	("Punishment Duration", "punishment-duration", "hard-action-duration"),
	("Punishment Threshold", "threshold", "threshold-maximum"),
	("Punishment Threshold Period", "threshold-duration", "threshold-duration"),
];

impl Filter {
	fn setting(&self, name: &str) -> &'static Key {
		conf::find(&format!("selfmod.{}.{name}", self.key)).expect("every filter has it")
	}

	fn definition(&self) -> Command {
		debug_assert!(PUNISHMENTS.iter().all(|(name, number)| HARD_ACTIONS[*number].eq_ignore_ascii_case(name)));
		let is_words = self.name == "words";
		let word = |description| StringBuilder::new("word", description).required(true).min_length(2).max_length(32);
		let choices = RESETS.iter().map(|(name, value, _)| (*name, *value));
		let resets = StringBuilder::new("key", "What to reset.").required(true);
		let edit = SubCommandBuilder::new("edit", "Change the filter.")
			.option(BooleanBuilder::new("enabled", "Whether the filter is on."))
			.option(BooleanBuilder::new("alert", "Whether to tell the member in the channel."))
			.option(BooleanBuilder::new("log", "Whether to post in the moderation log, if there is one."))
			.option(BooleanBuilder::new("delete", "Whether to delete the message."))
			.option(
				IntegerBuilder::new("punishment", "What happens to a member who reaches the threshold.")
					.choices(PUNISHMENTS.map(|(name, number)| (name, number as i64))),
			)
			.option(StringBuilder::new("punishment-duration", "How long the punishment lasts, such as 1h or 7d."))
			.option(
				IntegerBuilder::new("threshold", "How many times it can happen before the punishment.")
					.min_value(0)
					.max_value(100),
			)
			.option(StringBuilder::new("threshold-period", "In how much time it has to happen, such as 1m."));
		let mut command = guild_command(
			&format!("automod-{}", self.name),
			&format!("Manage what automod does about {}.", self.what),
			Permissions::MANAGE_GUILD,
		)
		.option(SubCommandBuilder::new("show", "View the filter."))
		.option(edit)
		.option(
			SubCommandBuilder::new("reset", "Set a part of the filter back to its default.")
				.option(resets.choices(choices.chain(is_words.then_some(("Words", "words"))))),
		);
		if is_words {
			command = command
				.option(SubCommandBuilder::new("add", "Block a word.").option(word("The word to block.")))
				.option(
					SubCommandBuilder::new("remove", "Stop blocking a word.")
						.option(word("The word to stop blocking.").autocomplete(true)),
				);
		}
		command.build()
	}
}

pub fn definitions() -> Vec<Command> {
	FILTERS.iter().map(Filter::definition).collect()
}

/// Runs the command after `automod-`.
pub async fn run(invocation: &mut Invocation, name: &str, options: &Options) -> Result {
	let filter = find(name)?;
	let guild = invocation.guild()?;
	let bot = invocation.bot.clone();
	let is_shown = options.subcommand.as_deref() == Some("show");
	let settings = if is_shown {
		bot.settings.get(guild).await?
	} else {
		invocation.defer(false).await?;
		let edit = bot.settings.edit(guild).await?;
		let changes = changes(filter, options, &settings::json(&edit))?;
		let editor = Editor { user: invocation.user.id, roles: &invocation.roles };
		bot.change_settings(guild, edit, editor, changes).await.map_err(|error| match error {
			ChangeError::Invalid(errors)
				if errors.iter().all(|error| matches!(error.problem, Problem::TimeoutDuration { .. })) =>
			{
				Failure::Told(needs_duration("punishment-duration"))
			}
			ChangeError::Invalid(errors) => Failure::Told(invalid(&errors)),
			ChangeError::UnknownGuild => Failure::Told(crate::render::commands::not_ready()),
			ChangeError::Database(error) => error.into(),
		})?
	};
	let settings = settings::json(&settings);
	let value = |name| &settings[&filter.setting(name).property];
	let shown = render::Shown {
		title: filter.title,
		command: filter.name,
		is_enabled: value("enabled") == &Value::Bool(true),
		soft_action: value("soft-action").as_i64().unwrap_or_default(),
		hard_action: value("hard-action").as_i64().unwrap_or_default(),
		duration: value("hard-action-duration").as_i64().map(Duration::milliseconds),
		threshold: value("threshold-maximum").as_i64().unwrap_or_default(),
		period: Duration::milliseconds(value("threshold-duration").as_i64().unwrap_or_default()),
		words: (filter.name == "words").then(|| value("raw")),
	};
	invocation.answer(Answer::card(render::filter(&shown, !is_shown))).await
}

/// What someone changes, by the current settings.
fn changes(filter: &Filter, options: &Options, current: &Value) -> Result<Vec<(&'static Key, Value)>> {
	let of = |name| &current[&filter.setting(name).property];
	let soft_action = of("soft-action").as_i64().unwrap_or_default();
	let mut changes = Vec::new();
	match options.subcommand.as_deref() {
		Some("edit") => {
			if let Some(enabled) = options.boolean("enabled") {
				changes.push((filter.setting("enabled"), enabled.into()));
			}
			let next = ACTIONS.iter().fold(soft_action, |bits, (name, bit)| match options.boolean(name) {
				Some(true) => bits | bit,
				Some(false) => bits & !bit,
				None => bits,
			});
			if next != soft_action {
				changes.push((filter.setting("soft-action"), next.into()));
			}
			for (option, name) in [("punishment", "hard-action"), ("threshold", "threshold-maximum")] {
				if let Some(number) = options.integer(option) {
					changes.push((filter.setting(name), number.into()));
				}
			}
			for (option, name) in
				[("punishment-duration", "hard-action-duration"), ("threshold-period", "threshold-duration")]
			{
				if let Some(text) = options.string(option) {
					changes.push((filter.setting(name), conf::parse_duration(filter.setting(name), text)?));
				}
			}
			if changes.is_empty() {
				return Err(Failure::Told(render::nothing_to_change()));
			}
		}
		Some("reset") => {
			let value = options.string("key").unwrap_or_default();
			if value == "words" && filter.name == "words" {
				changes.push((filter.setting("raw"), Value::Null));
			} else {
				let (_, _, name) = RESETS
					.iter()
					.find(|(_, reset, _)| *reset == value)
					.ok_or_else(|| anyhow::anyhow!("no such reset"))?;
				// Each of these is one bit of the same setting.
				let bit = ACTIONS.iter().find(|(name, _)| *name == value).map(|(_, bit)| *bit);
				changes.push((filter.setting(name), bit.map_or(Value::Null, |bit| (soft_action & !bit).into())));
			}
		}
		Some(action @ ("add" | "remove")) => {
			let typed = options.string("word").unwrap_or_default().trim();
			let word = typed.to_lowercase();
			let mut words = of("raw").as_array().cloned().unwrap_or_default();
			let find = |is_it: &dyn Fn(&str) -> bool| words.iter().position(|other| other.as_str().is_some_and(is_it));
			// Older lists have words such as `KoT`, for `кот`.
			let index = find(&|other| other == typed)
				.or_else(|| find(&|other| other == word))
				.or_else(|| find(&|other| is_same_word(other, &word)));
			match (action, index) {
				("add", None) => words.push(word.into()),
				("add", Some(_)) => return Err(Failure::Told(render::word_exists(&word))),
				(_, Some(index)) => _ = words.remove(index),
				(_, None) => return Err(Failure::Told(render::word_unknown(&word))),
			}
			changes.push((filter.setting("raw"), words.into()));
		}
		_ => return Err(anyhow::anyhow!("a filter has an unknown subcommand").into()),
	}
	Ok(changes)
}

/// The blocked words, to remove one.
pub async fn complete(invocation: &Invocation, options: &Options) -> Result<Vec<Choice>> {
	let (Some((_, text)), Some(guild)) = (options.focused(), invocation.guild) else { return Ok(Vec::new()) };
	let settings = invocation.bot.settings.get(guild).await?;
	let words = settings.selfmod_filter_raw.iter().map(|word| (word.to_string(), word.to_string()));
	Ok(words.filter(conf::matches(text)).collect())
}

fn find(name: &str) -> Result<&'static Filter> {
	Ok(FILTERS.iter().find(|filter| filter.name == name).ok_or_else(|| anyhow::anyhow!("no such filter"))?)
}
