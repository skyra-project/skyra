use std::ops::Range;

use aether_db::GuildSettings;

/// Only letters that have a case count, so spaces and emojis neither hide
/// capitals nor make a message long enough.
pub fn capitals(content: &str, settings: &GuildSettings) -> bool {
	let (mut upper, mut cased) = (0i64, 0i64);
	for character in content.chars() {
		upper += i64::from(character.is_uppercase());
		cased += i64::from(character.is_uppercase() || character.is_lowercase());
	}
	cased > 0
		&& cased >= i64::from(settings.selfmod_capitals_minimum)
		&& upper * 100 >= cased * i64::from(settings.selfmod_capitals_maximum)
}

pub fn newlines(text: &str, maximum: i16) -> bool {
	let maximum = usize::try_from(maximum).unwrap_or(0);
	maximum > 0 && text.split('\n').count() > maximum
}

/// The text with each range replaced, such as to censor or to highlight the
/// words of an [`Infraction`](crate::Infraction).
pub fn replace(text: &str, ranges: &[Range<usize>], replacement: impl Fn(&str) -> String) -> String {
	let mut output = String::with_capacity(text.len());
	let mut last = 0;
	for range in ranges {
		output.push_str(&text[last..range.start]);
		output.push_str(&replacement(&text[range.clone()]));
		last = range.end;
	}
	output.push_str(&text[last..]);
	output
}
