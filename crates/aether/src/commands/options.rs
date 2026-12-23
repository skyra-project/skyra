use std::sync::LazyLock;

use regex::Regex;
use time::Duration;
use twilight_model::{
	application::interaction::{
		InteractionDataResolved, InteractionMember,
		application_command::{CommandData, CommandDataOption, CommandOptionValue},
	},
	channel::{Attachment, ChannelType},
	guild::Permissions,
	id::{
		Id,
		marker::{ChannelMarker, MessageMarker, RoleMarker, UserMarker},
	},
	user::User,
};

use super::Failure;
use crate::render::commands as render;

/// What a member filled in.
pub struct Options {
	pub subcommand: Option<String>,
	values: Vec<CommandDataOption>,
	resolved: Option<InteractionDataResolved>,
	target: Option<Id<UserMarker>>,
}

impl Options {
	pub fn new(data: CommandData) -> Self {
		let mut values = data.options;
		let mut subcommand = None;
		if let Some(CommandDataOption { name, value: CommandOptionValue::SubCommand(options) }) = values.first() {
			(subcommand, values) = (Some(name.clone()), options.clone());
		}
		Self { subcommand, values, resolved: data.resolved, target: data.target_id.map(Id::cast) }
	}

	fn get(&self, name: &str) -> Option<&CommandOptionValue> {
		self.values.iter().find(|option| option.name == name).map(|option| &option.value)
	}

	/// The option that the member is writing, and what it has so far.
	pub fn focused(&self) -> Option<(&str, &str)> {
		self.values.iter().find_map(|option| match &option.value {
			CommandOptionValue::Focused(text, _) => Some((&*option.name, &**text)),
			_ => None,
		})
	}

	pub fn string(&self, name: &str) -> Option<&str> {
		match self.get(name)? {
			CommandOptionValue::String(value) => Some(value),
			_ => None,
		}
	}

	pub fn integer(&self, name: &str) -> Option<i64> {
		match self.get(name)? {
			CommandOptionValue::Integer(value) => Some(*value),
			_ => None,
		}
	}

	pub fn boolean(&self, name: &str) -> Option<bool> {
		match self.get(name)? {
			CommandOptionValue::Boolean(value) => Some(*value),
			_ => None,
		}
	}

	pub fn role(&self, name: &str) -> Option<Id<RoleMarker>> {
		match self.get(name)? {
			CommandOptionValue::Role(id) => Some(*id),
			_ => None,
		}
	}

	pub fn channel(&self, name: &str) -> Option<Id<ChannelMarker>> {
		match self.get(name)? {
			CommandOptionValue::Channel(id) => Some(*id),
			_ => None,
		}
	}

	pub fn channel_kind(&self, name: &str) -> Option<ChannelType> {
		Some(self.resolved.as_ref()?.channels.get(&self.channel(name)?)?.kind)
	}

	/// What whoever used the command can do in a channel.
	pub fn channel_permissions(&self, name: &str) -> Option<Permissions> {
		Some(self.resolved.as_ref()?.channels.get(&self.channel(name)?)?.permissions)
	}

	pub fn user(&self, name: &str) -> Option<&User> {
		match self.get(name)? {
			CommandOptionValue::User(id) => self.resolved.as_ref()?.users.get(id),
			_ => None,
		}
	}

	/// The user whose menu has the command.
	pub fn target(&self) -> Option<&User> {
		self.resolved.as_ref()?.users.get(&self.target?)
	}

	/// `None` for a user who is not in the guild.
	pub fn member(&self, id: Id<UserMarker>) -> Option<&InteractionMember> {
		self.resolved.as_ref()?.members.get(&id)
	}

	pub fn attachment(&self, name: &str) -> Option<&Attachment> {
		match self.get(name)? {
			CommandOptionValue::Attachment(id) => self.resolved.as_ref()?.attachments.get(id),
			_ => None,
		}
	}

	pub fn duration(&self, name: &str, minimum: Duration, maximum: Duration) -> Result<Option<Duration>, Failure> {
		self.string(name).map(|text| read_duration(text, minimum, maximum)).transpose()
	}
}

pub fn read_duration(text: &str, minimum: Duration, maximum: Duration) -> Result<Duration, Failure> {
	let duration = parse_duration(text).ok_or_else(|| Failure::Told(render::unknown_duration(text)))?;
	if duration < minimum || duration > maximum {
		return Err(Failure::Told(render::duration_out_of_range(minimum, maximum)));
	}
	Ok(duration)
}

/// Reads the link of a message, or its ID, which does not say its channel.
pub fn read_message(text: &str) -> Option<(Option<Id<ChannelMarker>>, Id<MessageMarker>)> {
	static MESSAGE: LazyLock<Regex> = LazyLock::new(|| {
		Regex::new(r"^(?:https://(?:\w+\.)?discord(?:app)?\.com/channels/\d+/(\d+)/)?(\d+)$").expect("it is valid")
	});
	let ids = MESSAGE.captures(text.trim())?;
	let channel = ids.get(1).map(|id| id.as_str().parse()).transpose().ok()?;
	Some((channel, ids[2].parse().ok()?))
}

/// Reads `1d 12h`, `2 weeks and 3 days`, or a number of seconds.
fn parse_duration(text: &str) -> Option<Duration> {
	let text = text.trim().to_lowercase().replace(',', "");
	let milliseconds = |seconds: f64| Duration::milliseconds((seconds * 1000.0).clamp(-1e15, 1e15) as i64);
	if let Ok(seconds) = text.parse::<f64>() {
		return seconds.is_finite().then(|| milliseconds(seconds));
	}

	let mut rest = &*text;
	let mut total = 0.0;
	while !rest.is_empty() {
		let (number, after) = rest.split_at(rest.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(rest.len()));
		let after = after.trim_start();
		let (unit, after) = after.split_at(after.find(|c: char| !c.is_alphabetic()).unwrap_or(after.len()));
		let seconds = match unit {
			"s" | "sec" | "secs" | "second" | "seconds" => 1.0,
			"m" | "min" | "mins" | "minute" | "minutes" => 60.0,
			"h" | "hr" | "hrs" | "hour" | "hours" => 3600.0,
			"d" | "day" | "days" => 86_400.0,
			"w" | "wk" | "wks" | "week" | "weeks" => 604_800.0,
			"b" | "mo" | "month" | "months" => 2_628_000.0,
			"y" | "yr" | "yrs" | "year" | "years" => 31_536_000.0,
			_ => return None,
		};
		total += number.parse::<f64>().ok()? * seconds;
		rest = after.trim_start();
		rest = rest.strip_prefix("and ").unwrap_or(rest).trim_start();
	}
	(!text.is_empty()).then(|| milliseconds(total))
}

#[test]
fn durations() {
	let hours = |hours| Some(Duration::hours(hours));
	for (text, expected) in [
		("1d12h", hours(36)),
		("1 day, 12 hours", hours(36)),
		("1.5h and 30m", hours(2)),
		("3600", hours(1)),
		("0", hours(0)),
		("soon", None),
		("5", Some(Duration::seconds(5))),
		("1d nonsense", None),
		("", None),
		("-1h", None),
		("99999999999999999999y", Some(Duration::milliseconds(1_000_000_000_000_000))),
	] {
		assert_eq!(parse_duration(text), expected, "{text}");
	}
}
