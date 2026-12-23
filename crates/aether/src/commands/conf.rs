//! `/conf`, which views and changes the settings of a guild.

use std::sync::LazyLock;

use aether_automod::is_same_word;
use aether_db::settings::{KEYS, Key, Kind};
use aether_store::Guild;
use regex::Regex;
use reqwest::Url;
use serde_json::{Value, json};
use time::Duration;
use twilight_model::{
	application::command::Command,
	guild::Permissions,
	id::{Id, marker::GenericMarker},
};
use twilight_util::builder::command::{StringBuilder, SubCommandBuilder};

use super::{Answer, Choice, Failure, Invocation, Result, guild_command, options::Options};
use crate::{
	render::settings as render,
	settings::{self, ChangeError, Editor, LANGUAGES, encode_emoji, is_channel_of},
};

pub fn definition() -> Command {
	let key = || StringBuilder::new("key", "The name of the setting.").autocomplete(true);
	let value = || {
		StringBuilder::new("value", "The value, such as a channel, a role, a duration, or text.")
			.autocomplete(true)
			.required(true)
	};
	guild_command("conf", "View and change this server's settings.", Permissions::MANAGE_GUILD)
		.option(SubCommandBuilder::new("show", "View the settings, or the value of one of them.").option(key()))
		.option(
			SubCommandBuilder::new("set", "Change a setting, or add a value to a list.")
				.option(key().required(true))
				.option(value()),
		)
		.option(
			SubCommandBuilder::new("remove", "Remove a value from a list, or clear a setting.")
				.option(key().required(true))
				.option(value()),
		)
		.option(
			SubCommandBuilder::new("reset", "Set a setting back to its default value.").option(key().required(true)),
		)
		.build()
}

pub async fn run(invocation: &mut Invocation, options: &Options) -> Result {
	let name = options.string("key").map(|key| key.trim().to_lowercase()).unwrap_or_default();
	if options.subcommand.as_deref() == Some("show") {
		return show(invocation, &name).await;
	}
	let key = find(&name).ok_or_else(|| Failure::Told(render::unknown_key(&name)))?;
	let guild = invocation.guild()?;
	invocation.defer(false).await?;

	let bot = invocation.bot.clone();
	let edit = bot.settings.edit(guild).await?;
	let current = settings::json(&edit)[&key.property].take();
	let text = options.string("value").unwrap_or_default().trim();
	let parsed = || {
		let parsed = bot.store.read(guild, |guild| parse(guild, key, text));
		parsed.ok_or_else(|| Failure::Told(super::render::not_ready()))?
	};
	let value = match (options.subcommand.as_deref(), current) {
		(Some("reset"), _) => Value::Null,
		(Some("set"), Value::Array(mut entries)) => {
			let value = parsed()?;
			if entries.contains(&value) || entries.iter().any(|entry| is_same(key, entry, &value)) {
				return Err(Failure::Told(render::already_set(key, &value, true)));
			}
			entries.push(value);
			entries.into()
		}
		(Some("set"), current) => {
			let value = parsed()?;
			if current == value {
				return Err(Failure::Told(render::already_set(key, &value, false)));
			}
			value
		}
		(Some("remove"), Value::Array(mut entries)) => {
			// What the list has may be about something that was deleted.
			let value = Value::from(text.trim_matches(|c| "<#@&>".contains(c)));
			let value = if entries.contains(&value) { value } else { parsed()? };
			let is_value = |entry: &Value| *entry == value;
			let index = entries.iter().position(is_value);
			match index.or_else(|| entries.iter().position(|entry| is_same(key, entry, &value))) {
				Some(index) => _ = entries.remove(index),
				None => return Err(Failure::Told(render::not_in_list(key, &value))),
			}
			entries.into()
		}
		(Some("remove"), _) => Value::Null,
		_ => return Err(anyhow::anyhow!("/conf has an unknown subcommand").into()),
	};

	let editor = Editor { user: invocation.user.id, roles: &invocation.roles };
	let settings = bot.change_settings(guild, edit, editor, vec![(key, value)]).await.map_err(|error| match error {
		ChangeError::Invalid(errors) => Failure::Told(render::invalid(&errors)),
		ChangeError::UnknownGuild => Failure::Told(super::render::not_ready()),
		ChangeError::Database(error) => error.into(),
	})?;
	invocation.answer(Answer::text(render::changed(key, &settings::json(&settings)[&key.property]))).await
}

/// Whether two words of a list block the same, as older lists have `KoT` for
/// `кот`.
fn is_same(key: &Key, a: &Value, b: &Value) -> bool {
	let is_same = |(a, b)| key.check_length(b).is_ok() && is_same_word(a, b);
	key.kind == Kind::Word && a.as_str().zip(b.as_str()).is_some_and(is_same)
}

/// Shows one setting, those whose names start the same, or every one that was
/// changed.
async fn show(invocation: &mut Invocation, name: &str) -> Result {
	let settings = settings::json(&*invocation.bot.settings.get(invocation.guild()?).await?);
	if let Some(key) = find(name) {
		let card = render::one(key, &settings[&key.property]);
		return invocation.answer(Answer::card(card)).await;
	}
	let defaults = settings::json(&aether_db::GuildSettings::default());
	let group = format!("{}.", name.trim_end_matches('.'));
	let keys = keys().filter(|key| {
		if name.is_empty() { settings[&key.property] != defaults[&key.property] } else { key.name.starts_with(&group) }
	});
	let values = keys.map(|key| (key, &settings[&key.property])).collect::<Vec<_>>();
	if values.is_empty() && !name.is_empty() {
		return Err(Failure::Told(render::unknown_key(name)));
	}
	invocation.answer(Answer::card(render::many(name, &values))).await
}

/// The settings that have no commands of their own.
fn keys() -> impl Iterator<Item = &'static Key> {
	KEYS.iter().filter(|key| key.kind != Kind::Structured)
}

pub fn find(name: &str) -> Option<&'static Key> {
	keys().find(|key| key.name == name)
}

pub async fn complete(invocation: &Invocation, options: &Options) -> Result<Vec<Choice>> {
	let Some((option, text)) = options.focused() else { return Ok(Vec::new()) };
	if option == "key" {
		return Ok(keys().map(|key| (key.name.to_owned(), key.name.to_owned())).filter(matches(text)).collect());
	}
	let name = options.string("key").unwrap_or_default().trim().to_lowercase();
	let (Some(key), Some(id)) = (find(&name), invocation.guild) else { return Ok(Vec::new()) };
	let settings = settings::json(&*invocation.bot.settings.get(id).await?);
	let current = settings[&key.property].as_array().filter(|_| options.subcommand.as_deref() == Some("remove"));
	let choices = invocation.bot.store.read(id, |guild| match current {
		Some(entries) => {
			let entries = entries.iter().filter_map(Value::as_str);
			entries.map(|entry| (render::plain(guild, key.kind, entry), entry.to_owned())).collect()
		}
		None => values(guild, key.kind),
	});
	Ok(choices.unwrap_or_default().into_iter().filter(matches(text)).collect())
}

/// Keeps what has every word that someone wrote so far.
pub fn matches(text: &str) -> impl Fn(&Choice) -> bool {
	let words = text.to_lowercase().split_whitespace().map(ToOwned::to_owned).collect::<Vec<_>>();
	move |(name, value)| {
		let (name, value) = (name.to_lowercase(), value.to_lowercase());
		words.iter().all(|word| name.contains(word) || value.contains(word))
	}
}

/// The values to choose from, in Discord's order.
fn values(guild: &Guild, kind: Kind) -> Vec<Choice> {
	let same = |text: &str| (text.to_owned(), text.to_owned());
	match kind {
		Kind::Boolean => vec![same("on"), same("off")],
		Kind::HardAction => render::HARD_ACTIONS.iter().map(|name| same(name)).collect(),
		Kind::SoftAction => (0..=7).map(|bits| (render::soft_action(bits), bits.to_string())).collect(),
		Kind::Language => LANGUAGES.iter().map(|language| same(language)).collect(),
		Kind::TextChannel | Kind::VoiceChannel => {
			let mut channels =
				guild.channels.iter().filter(|(_, channel)| is_channel_of(kind, channel.kind)).collect::<Vec<_>>();
			channels.sort_by_key(|(id, channel)| (channel.position, **id));
			channels.iter().map(|(id, _)| (render::plain(guild, kind, &id.to_string()), id.to_string())).collect()
		}
		Kind::Role => {
			let mut roles = guild.roles.iter().filter(|(id, _)| id.cast() != guild.id).collect::<Vec<_>>();
			roles.sort_by_key(|(id, role)| (-role.position, **id));
			roles.iter().map(|(id, _)| (render::plain(guild, kind, &id.to_string()), id.to_string())).collect()
		}
		_ => Vec::new(),
	}
}

/// Reads what someone wrote as a value of the setting.
fn parse(guild: &Guild, key: &'static Key, text: &str) -> Result<Value> {
	let unknown = || Failure::Told(render::unknown_value(key, text));
	let lowercase = text.to_lowercase();
	Ok(match key.kind {
		Kind::Boolean => match &*lowercase {
			"on" | "true" | "t" | "yes" | "y" | "enable" | "enabled" | "1" | "+" => true.into(),
			"off" | "false" | "f" | "no" | "n" | "disable" | "disabled" | "0" | "-" => false.into(),
			_ => return Err(unknown()),
		},
		Kind::Duration { .. } => parse_duration(key, text)?,
		Kind::Integer { .. } => text.parse::<i64>().map_err(|_| unknown())?.into(),
		Kind::HardAction => {
			let named = render::HARD_ACTIONS.iter().position(|name| *name == lowercase);
			named.or_else(|| text.parse().ok()).ok_or_else(unknown)?.into()
		}
		Kind::SoftAction => {
			let named = (0..=7).find(|bits| render::soft_action(*bits) == lowercase);
			named.or_else(|| text.parse().ok()).ok_or_else(unknown)?.into()
		}
		Kind::TextChannel | Kind::VoiceChannel => {
			let channels = guild.channels.iter().filter(|(_, channel)| is_channel_of(key.kind, channel.kind));
			let names = channels.map(|(id, channel)| (id.cast(), channel.name.as_deref().unwrap_or_default()));
			find_id(names, text).ok_or_else(unknown)?
		}
		Kind::Role => {
			let names = guild.roles.iter().map(|(id, role)| (id.cast(), &*role.name));
			find_id(names.filter(|(id, _)| *id != guild.id.cast::<GenericMarker>()), text).ok_or_else(unknown)?
		}
		Kind::Language => {
			let language = LANGUAGES.iter().find(|language| language.eq_ignore_ascii_case(text));
			(*language.ok_or_else(unknown)?).into()
		}
		Kind::Guild => json!(text.parse::<Id<GenericMarker>>().map_err(|_| unknown())?),
		Kind::Word => lowercase.into(),
		Kind::Hostname => {
			let (prefix, rest) = text.strip_prefix("*.").map_or(("", text), |rest| ("*.", rest));
			let url = Url::parse(rest).ok().filter(|url| url.has_host());
			let url = url.map_or_else(|| Url::parse(&format!("https://{rest}")), Ok).map_err(|_| unknown())?;
			format!("{prefix}{}", url.host_str().ok_or_else(unknown)?).into()
		}
		Kind::InviteCode => {
			static INVITE: LazyLock<Regex> = LazyLock::new(|| {
				Regex::new(r"(?i)^(?:(?:https?://)?(?:discord\.gg|discord(?:app)?\.com/invite)/)?([\w-]+)/?$")
					.expect("it is valid")
			});
			INVITE.captures(text).ok_or_else(unknown)?[1].into()
		}
		Kind::Emoji => parse_emoji(text).into(),
		Kind::Structured => return Err(unknown()),
	})
}

pub fn parse_duration(key: &'static Key, text: &str) -> Result<Value> {
	let Kind::Duration { maximum } = key.kind else { return Err(anyhow::anyhow!("not a duration").into()) };
	let duration = super::options::read_duration(text, Duration::ZERO, Duration::milliseconds(maximum))?;
	Ok(i64::try_from(duration.whole_milliseconds())?.into())
}

/// Finds a channel or role by its mention, ID or name, unless several have it.
fn find_id<'a>(entries: impl Iterator<Item = (Id<GenericMarker>, &'a str)>, text: &str) -> Option<Value> {
	let id = text.trim_matches(|c| "<#@&>".contains(c)).parse::<Id<GenericMarker>>().ok();
	let name = text.trim_start_matches(['#', '@']);
	let mut named = Vec::new();
	for (entry, entry_name) in entries {
		if Some(entry) == id {
			return Some(json!(entry));
		}
		if entry_name.eq_ignore_ascii_case(name) {
			named.push(entry);
		}
	}
	if let [id] = *named { Some(json!(id)) } else { None }
}

/// Turns `<:name:id>` or an emoji of Unicode into what the settings have.
pub fn parse_emoji(text: &str) -> String {
	static CUSTOM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^<(a?):\w+:(\d+)>$").expect("it is valid"));
	match CUSTOM.captures(text) {
		Some(emoji) => format!("{}{}", if emoji[1].is_empty() { 's' } else { 'a' }, &emoji[2]),
		None => encode_emoji(text),
	}
}
