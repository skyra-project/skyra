//! The settings and the answers of the commands that change them.

use aether_db::settings::{InvalidValue, Key, Kind, Problem};
use aether_store::Guild;
use percent_encoding::percent_decode_str;
use serde_json::Value;
use time::Duration;
use twilight_model::channel::message::Component;

use super::{
	MAXIMUM_CARD, MAXIMUM_TEXT, Tone, card,
	commands::{TICK, refusal},
	duration, escape, length, shorten, text,
};

/// By their number in the settings.
pub const HARD_ACTIONS: [&str; 7] = ["nothing", "warning", "kick", "mute", "softban", "ban", "timeout"];

pub fn soft_action(bits: i64) -> String {
	let parts = [(1, "delete it"), (4, "tell the member"), (2, "log it")];
	let parts = parts.iter().filter(|(bit, _)| bits & bit != 0).map(|(_, name)| *name).collect::<Vec<_>>();
	if parts.is_empty() { "nothing".to_owned() } else { parts.join(", ") }
}

/// An entry of a list without formatting, for a menu.
pub fn plain(guild: &Guild, kind: Kind, value: &str) -> String {
	let deleted = || format!("deleted ({value})");
	match kind {
		Kind::TextChannel | Kind::VoiceChannel => {
			let channel = value.parse().ok().and_then(|id| guild.channels.get(&id));
			let name = channel.and_then(|channel| channel.name.as_deref());
			name.map_or_else(
				deleted,
				|name| if kind == Kind::TextChannel { format!("#{name}") } else { name.to_owned() },
			)
		}
		Kind::Role => {
			let role = value.parse().ok().and_then(|id| guild.roles.get(&id));
			role.map_or_else(deleted, |role| format!("@{}", role.name))
		}
		Kind::Emoji => {
			let custom = value.get(1..).and_then(|id| id.parse().ok());
			match (custom.and_then(|id| guild.emojis.get(&id)), custom) {
				(Some(emoji), _) => format!(":{}:", emoji.name),
				(None, Some(id)) => format!("custom emoji {id}"),
				(None, None) => percent_decode_str(value).decode_utf8_lossy().into(),
			}
		}
		_ => value.to_owned(),
	}
}

pub fn emoji(value: &str) -> String {
	match value.split_at_checked(1) {
		_ if value.contains('%') => percent_decode_str(value).decode_utf8_lossy().into(),
		Some(("a", id)) => format!("<a:emoji:{id}>"),
		Some((_, id)) => format!("<:emoji:{id}>"),
		None => value.to_owned(),
	}
}

fn code(text: &str) -> String {
	format!("`{}`", text.replace('`', "'"))
}

pub fn show(kind: Kind, value: &Value, maximum: usize) -> String {
	match value {
		Value::Null => "not set".to_owned(),
		Value::Array(entries) if entries.is_empty() => "none".to_owned(),
		Value::Array(entries) => {
			let mut shown = String::new();
			for (index, entry) in entries.iter().enumerate() {
				let entry = show(kind, entry, maximum);
				if index > 0 && length(&shown) + length(&entry) + 20 > maximum {
					return format!("{shown} and {} more", entries.len() - index);
				}
				shown = if index == 0 { entry } else { format!("{shown}, {entry}") };
			}
			shown
		}
		Value::Bool(value) => if *value { "on" } else { "off" }.to_owned(),
		Value::Number(number) => {
			let number = number.as_i64().unwrap_or_default();
			match kind {
				Kind::HardAction => {
					let name = usize::try_from(number).ok().and_then(|number| HARD_ACTIONS.get(number));
					name.map_or_else(|| number.to_string(), |name| (*name).to_owned())
				}
				Kind::SoftAction => soft_action(number),
				Kind::Duration { .. } if number == 0 => "none".to_owned(),
				Kind::Duration { .. } => duration(Duration::milliseconds(number)),
				_ => number.to_string(),
			}
		}
		Value::String(text) => match kind {
			Kind::TextChannel | Kind::VoiceChannel => format!("<#{text}>"),
			Kind::Role => format!("<@&{text}>"),
			Kind::Emoji => emoji(text),
			_ => code(text),
		},
		Value::Object(_) => String::new(),
	}
}

pub fn unknown_key(name: &str) -> String {
	refusal(
		&format!("I don't have a setting called **{}**.", escape(&shorten(name, 100))),
		"Choose one from the menu that `key` shows.",
	)
}

pub fn unknown_value(key: &Key, value: &str) -> String {
	let what = match key.kind {
		Kind::Boolean => "It has to be `on` or `off`.",
		Kind::TextChannel => "It has to be a text or announcement channel of this server.",
		Kind::VoiceChannel => "It has to be a voice channel of this server.",
		Kind::Role => "It has to be a role of this server.",
		Kind::Integer { .. } => "It has to be a number.",
		Kind::Guild => "It has to be the ID of a server.",
		Kind::Hostname => "It has to be a website, like `example.com`.",
		Kind::InviteCode => "It has to be an invite.",
		Kind::Word => "It has to be in lower case, with something else than `*`.",
		_ => "Choose one from the menu that `value` shows.",
	};
	refusal(&format!("**{}** can't be **{}**.", key.name, escape(&shorten(value, 100))), what)
}

/// `option` is where to set it.
pub fn needs_duration(option: &str) -> String {
	refusal(
		"A mute or timeout by automod needs a duration from 5 seconds to 28 days.",
		&format!("Set `{option}` first."),
	)
}

pub fn invalid(errors: &[InvalidValue]) -> String {
	let lines = errors.iter().map(|InvalidValue { key, problem }| match problem {
		Problem::TimeoutDuration { .. } => needs_duration(key.name),
		Problem::Type { value: Value::String(text) } if key.kind == Kind::Emoji => refusal(
			&format!(
				"I don't know the emoji **{}**.",
				escape(&shorten(&percent_decode_str(text).decode_utf8_lossy(), 100))
			),
			"",
		),
		Problem::Type { value: Value::String(text) } => unknown_value(key, text),
		Problem::WordRange { value } => refusal(
			&format!("**{}** has a range I can't use.", escape(&shorten(value, 100))),
			"Write the lower letter first, such as `[a-z]`. Emoji can't be in a range.",
		),
		problem => {
			refusal(&format!("I can't change **{}**: {}.", key.name, escape(&shorten(&problem.to_string(), 200))), "")
		}
	});
	shorten(&lines.collect::<Vec<_>>().join("\n"), 2000)
}

pub fn already_set(key: &Key, value: &Value, is_list: bool) -> String {
	let value = show(key.kind, value, 200);
	let state = if is_list { "already has" } else { "is already" };
	refusal(&format!("**{}** {state} {value}.", key.name), "")
}

pub fn not_in_list(key: &Key, value: &Value) -> String {
	refusal(&format!("**{}** doesn't have {}.", key.name, show(key.kind, value, 200)), "")
}

pub fn changed(key: &Key, value: &Value) -> String {
	format!("{TICK} **{}** is now: {}", key.name, show(key.kind, value, 1500))
}

pub fn one(key: &Key, value: &Value) -> Vec<Component> {
	let value = show(key.kind, value, MAXIMUM_TEXT - 50);
	card(Tone::Blue, vec![text(format!("**{}**", key.name)), text(value)])
}

/// The settings of a group, or those that were changed when `group` is empty.
pub fn many(group: &str, values: &[(&Key, &Value)]) -> Vec<Component> {
	let (headline, footer) = match group {
		"" => ("**Settings**".to_owned(), "Settings that were never changed are not shown. Choose a `key` to see one."),
		group => (format!("**Settings** · {}", escape(group)), "Use `/conf set` to change one."),
	};
	let mut texts = vec![headline];
	let mut used = 300;
	let mut lines = String::new();
	for (index, (key, value)) in values.iter().enumerate() {
		let line = format!("{}: {}\n", key.name, show(key.kind, value, 150));
		used += length(&line);
		if used > MAXIMUM_CARD {
			lines.push_str(&format!(
				"-# And {} more. Choose a `key` such as `channels.logs` to see fewer.",
				values.len() - index
			));
			break;
		}
		if length(&lines) + length(&line) > MAXIMUM_TEXT - 100 {
			texts.push(std::mem::take(&mut lines));
		}
		lines.push_str(&line);
	}
	if values.is_empty() {
		lines.push_str("Nothing was changed yet.");
	}
	texts.push(lines);
	texts.push(format!("-# {footer}"));
	card(Tone::Blue, texts.into_iter().map(text).collect())
}
