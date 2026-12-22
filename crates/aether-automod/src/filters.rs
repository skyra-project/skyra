use std::{ops::Range, sync::LazyLock};

use aether_db::GuildSettings;
use regex::Regex;

/// A custom emoji, a flag, a keycap, or one of Unicode with all that is joined
/// to it. Symbols such as `©` only count when they are shown as an emoji.
pub(crate) static EMOJI: LazyLock<Regex> = LazyLock::new(|| {
	const PICTURE: &str = r"(?:\p{Emoji_Presentation}\x{FE0F}?|\p{Extended_Pictographic}\x{FE0F})\p{Emoji_Modifier}?|\p{Extended_Pictographic}\p{Emoji_Modifier}";
	let joined = r"(?:\x{200D}\p{Extended_Pictographic}\x{FE0F}?\p{Emoji_Modifier}?)*";
	let pattern = format!(
		r"<a?:\w+:\d+>|\p{{Regional_Indicator}}{{2}}|[0-9#*]\x{{FE0F}}?\x{{20E3}}|(?:{PICTURE})(?:{joined}|[\x{{E0020}}-\x{{E007F}}]+)"
	);
	Regex::new(&pattern).expect("the pattern is valid")
});

/// Discord shows no spoilers in code, where `||` is an operator.
static SPOILER: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(r"(?s)```.*?```|`[^`]+`|(\|\|.+?\|\|)").expect("the pattern is valid"));

/// Only letters that have a case count, so spaces and emojis neither hide
/// capitals nor make a message long enough. Nobody sees the names of emojis.
pub fn capitals(content: &str, settings: &GuildSettings) -> bool {
	static CUSTOM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<a?:\w+:\d+>").expect("the pattern is valid"));
	let (mut upper, mut cased) = (0i64, 0i64);
	for character in CUSTOM.split(content).flat_map(str::chars) {
		upper += i64::from(character.is_uppercase());
		cased += i64::from(character.is_uppercase() || character.is_lowercase());
	}
	cased > 0
		&& cased >= i64::from(settings.selfmod_capitals_minimum)
		&& upper * 100 >= cased * i64::from(settings.selfmod_capitals_maximum)
}

pub fn newlines(text: &str, maximum: i16) -> bool {
	exceeds(text.split('\n').count(), maximum)
}

pub fn emojis(text: &str, maximum: i16) -> bool {
	exceeds(EMOJI.find_iter(text).count(), maximum)
}

pub fn spoilers(text: &str, maximum: i16) -> bool {
	exceeds(SPOILER.captures_iter(text).filter(|found| found.get(1).is_some()).count(), maximum)
}

fn exceeds(count: usize, maximum: i16) -> bool {
	maximum > 0 && usize::try_from(maximum).is_ok_and(|maximum| count > maximum)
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

#[test]
fn counts_what_is_shown() {
	let count = |text| EMOJI.find_iter(text).count();
	assert_eq!(count("<:blob:123456789012345678> <a:wave:123456789012345678> 😀😀"), 4);
	// A family, a skin tone, a heart, the flags of Spain and Scotland, a keycap.
	assert_eq!(count("👨‍👩‍👧‍👦 👍🏽 ✌🏽 ❤️ 🇪🇸 🏴󠁧󠁢󠁳󠁣󠁴󠁿 1️⃣"), 7);
	assert_eq!(count("❤️‍🔥 🏳️‍🌈 🧑🏽‍🚀"), 3);
	assert_eq!(count("123 #1 © ™ ❤ 日本 :smile:"), 0);

	let settings = GuildSettings { selfmod_capitals_minimum: 5, ..GuildSettings::default() };
	assert!(capitals("HELLO <:kekw:123456789012345678>", &settings));
	assert!(!capitals("hello <:KEKW:123456789012345678> <a:KEKW:123456789012345678>", &settings));

	assert!(spoilers("||h||||e||||y||", 2));
	assert!(!spoilers("||h||||e||||y||", 3));
	assert!(!spoilers("```\na || b || c || d\n``` `a || b || c`", 1));
	assert!(spoilers("||a\nb|| ||c||", 1));
	assert!(!spoilers("||||||||", 1) && !emojis("😀", 0));
}
