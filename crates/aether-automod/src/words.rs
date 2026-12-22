//! Finds blocked words with the rules of v6, which the saved lists are made for.
//!
//! v6 replaces look-alike letters with Latin ones, in the words and in the text,
//! and saves the words that way: `кот` is `KoT`. The same search then looks at
//! up to three more readings of a text, which only add to what v6 finds:
//!
//! - In lower case, as v6 only knows some of the capitals of other scripts.
//! - With more look-alike letters, for words of three Latin letters or more.
//! - For ranges of other scripts such as `[а-я]`, only what has a letter of
//!   another script. With look-alikes, that range has most of the Latin letters.
//!
//! The matcher sees most emojis as two letters or more. In a group such as
//! `[😀😁]`, one of them would match many other emojis, so those words become one
//! word for each emoji.

use std::{
	collections::HashMap,
	ops::{Range, RangeInclusive},
	sync::LazyLock,
};

use regex::Regex;
use word_match::{BudgetExceeded, DEFAULT_BUDGET, Mode, WordErrorCode, WordSet, fold_confusables};

use crate::filters::EMOJI;

/// How many words one can become.
const READINGS: usize = 64;
/// How many words are found in a text.
const FOUND: usize = 25;
/// How many letters are too few to look for more look-alikes. They would be in
/// many words of other scripts.
const SHORT: usize = 2;
/// The end of the usual Latin letters.
const LAST_LATIN: char = '\u{24F}';

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WordProblem {
	/// It has nothing to look for, such as `**`, or would find every space.
	Empty,
	/// It has a range such as `[z-a]` or `[😀-😁]`.
	Range,
}

/// Checks a word that someone wants to block.
pub fn check_word(word: &str) -> Result<(), WordProblem> {
	if is_empty(word) {
		return Err(WordProblem::Empty);
	}
	let errors = WordSet::compile([word], Mode::Folded, 0).errors;
	let is_reversed = errors.iter().any(|error| error.code == WordErrorCode::ReversedRange);
	let words = Words::compile([word].into_iter());
	if is_reversed || readings(word).is_none() {
		return Err(WordProblem::Range);
	}
	let is_unused = words.words.size() == 0 && words.ranges.size() == 0;
	let finds_spaces = words.find("  \u{A0} ").is_ok_and(|found| !found.is_empty());
	if is_unused || finds_spaces { Err(WordProblem::Empty) } else { Ok(()) }
}

/// Whether two entries of a list block the same, so that `кот` is found where
/// v6 saved it as `KoT`.
pub fn is_same_word(a: &str, b: &str) -> bool {
	let key = |word: &str| fold_v6(&word.to_lowercase()).to_lowercase();
	// v6 made `[a-R]` of `[а-я]`, which blocks nothing.
	key(a) == key(b) && readings(a).is_some() == readings(b).is_some()
}

/// The blocked words of a guild.
#[derive(Debug)]
pub(crate) struct Words {
	/// As v6 has them.
	words: WordSet,
	/// Those with ranges of other scripts, with the look-alikes of each range.
	ranges: WordSet,
	/// The letters of those ranges.
	letters: Vec<RangeInclusive<char>>,
}

impl Words {
	/// Leaves out the words that cannot be used, which older settings may have.
	pub fn compile<'a>(list: impl Iterator<Item = &'a str>) -> Self {
		let (mut words, mut ranges, mut letters) = (Vec::new(), Vec::new(), Vec::new());
		for word in list.filter_map(readings).flatten() {
			let old = fold_v6(&word);
			if let Some(spread) = spread(&word) {
				// v6 makes Latin letters of such a range. Then only a letter next to
				// it can keep it from matching English.
				let is_safe = spread.is_kept || has_other_letter(&spread.around);
				ranges.push(spread.word);
				letters.extend(spread.ranges);
				if !is_safe {
					continue;
				}
			}
			if !is_empty(&old) {
				words.push(old);
			}
		}
		let compile = |words| WordSet::compile::<Vec<String>>(words, Mode::Folded, DEFAULT_BUDGET).set;
		letters.sort_unstable_by_key(|range| *range.start());
		letters.dedup_by(|next, previous| {
			let is_shared = next.start() <= previous.end();
			if is_shared {
				*previous = *previous.start()..=*previous.end().max(next.end());
			}
			is_shared
		});
		Self { words: compile(words), ranges: compile(ranges), letters }
	}

	/// Where the words are, in order and without overlaps.
	pub fn find(&self, text: &str) -> Result<Vec<Range<usize>>, BudgetExceeded> {
		let old = Reading::new(text, |letter, output| push_v6(output, letter));
		let mut found = old.find(&self.words, FOUND)?.map(|found| old.origin(found)).collect::<Vec<_>>();
		if text.is_ascii() {
			return Ok(found);
		}
		let more = self.find_more(text, &old, &mut found);
		if found.is_empty() {
			more?;
		}

		found.sort_unstable_by_key(|found| (found.start, found.end));
		found.dedup_by(|next, previous| {
			let is_shared = next.start < previous.end;
			if is_shared {
				previous.end = previous.end.max(next.end);
			}
			is_shared
		});
		found.truncate(FOUND);
		Ok(found)
	}

	/// What v6 does not find.
	fn find_more(&self, text: &str, old: &Reading, found: &mut Vec<Range<usize>>) -> Result<(), BudgetExceeded> {
		let lower =
			Reading::new(text, |letter, output| letter.to_lowercase().for_each(|letter| push_v6(output, letter)));
		if lower.text.to_lowercase() != old.text.to_lowercase() {
			found.extend(lower.find(&self.words, FOUND)?.map(|found| lower.origin(found)));
		}

		let more = Reading::new(text, |letter, output| {
			let start = output.len();
			letter.to_lowercase().for_each(|letter| push_v6(output, letter));
			if !output[start..].is_ascii() {
				let folded = fold_confusables(&output[start..]);
				output.truncate(start);
				output.push_str(&folded);
			}
		});
		if more.text != lower.text {
			let is_long = |found: &Range<usize>| {
				let found = &more.text[found.clone()];
				found.is_ascii() && found.bytes().filter(u8::is_ascii_alphanumeric).count() > SHORT
			};
			// Short ones do not count, but must not hide the others.
			let long = more.find(&self.words, 10 * FOUND)?.filter(is_long);
			found.extend(long.map(|found| more.origin(found)));
		}

		if self.ranges.size() > 0 {
			let mut other = Reading::default();
			for part in text.split_inclusive(char::is_whitespace) {
				let is_other = self.has_other_letter(part);
				for letter in part.chars() {
					other.push(letter, |letter, output| {
						if is_other || !letter.is_alphanumeric() {
							letter.to_lowercase().for_each(|letter| push_v6(output, letter));
						} else {
							// It is no word, and no gap in one.
							output.push('_');
						}
					});
				}
			}
			found.extend(other.find(&self.ranges, FOUND)?.map(|found| other.origin(found)));
		}
		Ok(())
	}

	/// Whether it has a letter that is not Latin, or one of the ranges.
	fn has_other_letter(&self, text: &str) -> bool {
		let is_in_range = |letter: char| self.letters.iter().any(|range| range.contains(&letter));
		has_other_letter(text) || text.chars().any(|letter| !letter.is_ascii() && is_in_range(letter))
	}
}

/// A text with some of its letters replaced.
#[derive(Default)]
struct Reading {
	text: String,
	/// For each of its bytes, the letter of the original text that it comes from.
	origins: Vec<(u32, u32)>,
	/// The length of the original text.
	length: u32,
}

impl Reading {
	fn new(text: &str, replace: impl Fn(char, &mut String)) -> Self {
		let mut reading = Self { text: String::with_capacity(text.len()), ..Self::default() };
		text.chars().for_each(|letter| reading.push(letter, &replace));
		reading
	}

	fn push(&mut self, letter: char, replace: impl Fn(char, &mut String)) {
		let start = self.length;
		self.length += letter.len_utf8() as u32;
		replace(letter, &mut self.text);
		self.origins.resize(self.text.len(), (start, self.length));
	}

	fn find(&self, words: &WordSet, limit: usize) -> Result<impl Iterator<Item = Range<usize>>, BudgetExceeded> {
		let found = words.find_all(&self.text, limit)?.into_iter();
		Ok(found.map(|found| found.start as usize..found.end as usize))
	}

	/// Where something is in the original text.
	fn origin(&self, found: Range<usize>) -> Range<usize> {
		self.origins[found.start].0 as usize..self.origins[found.end - 1].1 as usize
	}
}

/// Replaces look-alike letters as v6 does.
fn fold_v6(text: &str) -> String {
	text.chars().fold(String::with_capacity(text.len()), |mut output, letter| {
		push_v6(&mut output, letter);
		output
	})
}

/// The look-alike letters of v6, in order, each with the Latin ones.
static LOOK_ALIKES: LazyLock<Vec<(char, &str)>> = LazyLock::new(|| {
	let lines = include_str!("../data/confusables-v6.txt").lines().filter(|line| !line.starts_with('#'));
	let lines = lines.filter_map(|line| line.split_once('\t'));
	// The last one counts.
	let letters = lines.flat_map(|(base, letters)| letters.chars().map(move |letter| (letter, base)));
	let mut letters = letters.collect::<HashMap<_, _>>().into_iter().collect::<Vec<_>>();
	letters.sort_unstable();
	letters
});

fn push_v6(output: &mut String, letter: char) {
	/// In order. It has the accents, but not what other scripts need to be read,
	/// such as the vowels of Thai.
	static LEFT_OUT: LazyLock<Vec<RangeInclusive<u32>>> = LazyLock::new(|| {
		let lines = include_str!("../data/marks-v6.txt").lines().filter(|line| !line.starts_with('#'));
		let code = |code: &str| u32::from_str_radix(code, 16).expect("it is a code point");
		lines.map(|line| line.split_once('-').unwrap_or((line, line))).map(|(from, to)| code(from)..=code(to)).collect()
	});
	let is_left_out = || {
		let code = u32::from(letter);
		let index = LEFT_OUT.partition_point(|range| *range.end() < code);
		LEFT_OUT.get(index).is_some_and(|range| range.contains(&code))
	};
	if letter.is_ascii() {
		output.push(letter);
	} else if !is_left_out() {
		match LOOK_ALIKES.binary_search_by_key(&letter, |(letter, _)| *letter) {
			Ok(index) => output.push_str(LOOK_ALIKES[index].1),
			Err(_) => output.push(letter),
		}
	}
}

/// Whether a text has a letter that is not Latin.
fn has_other_letter(text: &str) -> bool {
	static OTHER: LazyLock<Regex> =
		LazyLock::new(|| Regex::new(r"[\p{L}\p{M}&&[^\p{Latin}\p{Common}\p{Inherited}]]").expect("it is valid"));
	OTHER.is_match(text)
}

/// The words to look for instead of one, or `None` if it cannot be used. An
/// older `[z-a]` means `[a-z]`.
fn readings(word: &str) -> Option<Vec<String>> {
	if is_empty(word) {
		return None;
	}
	let mut readings = vec![String::new()];
	let mut rest = word;
	while let Some((before, group, after)) = split_group(rest) {
		let mut options = Vec::new();
		let mut letters = String::new();
		let group = parts(group);
		let mut index = 0;
		while let Some(&part) = group.get(index) {
			if let Some(&[start, "-", end]) = group.get(index..index + 3) {
				// v6 made `[a-R]` of `[а-я]`, and nothing says what it was.
				let is_unclear = start > end && kind(start) != kind(end);
				if is_emoji(start) || is_emoji(end) || is_unclear {
					return None;
				}
				letters.extend([start.min(end), "-", start.max(end)]);
				index += 3;
				continue;
			}
			if is_emoji(part) {
				// Many emojis have it, and v6 leaves it out of the text.
				options.push(part.replace('\u{FE0F}', ""));
			} else {
				letters.push_str(part);
			}
			index += 1;
		}
		if !letters.is_empty() {
			options.push(format!("[{letters}]"));
		}
		if readings.len() * options.len() > READINGS {
			return None;
		}
		let with =
			|reading: &String| options.iter().map(|option| format!("{reading}{before}{option}")).collect::<Vec<_>>();
		readings = readings.iter().flat_map(with).collect();
		rest = after;
	}
	Some(readings.into_iter().map(|reading| reading + rest).collect())
}

/// Whether it is a digit, a small letter, a capital or something else.
fn kind(part: &str) -> [bool; 3] {
	[u8::is_ascii_digit, u8::is_ascii_lowercase, u8::is_ascii_uppercase]
		.map(|is_it| part.bytes().all(|byte| is_it(&byte)))
}

/// A word with ranges of other scripts.
struct Spread {
	/// With the Latin letters that look like each letter of the ranges.
	word: String,
	/// What is not in a group.
	around: String,
	ranges: Vec<RangeInclusive<char>>,
	/// v6 leaves the ranges as they are.
	is_kept: bool,
}

/// `None` if the word has no range of another script.
fn spread(word: &str) -> Option<Spread> {
	let (mut output, mut around, mut ranges) = (String::new(), String::new(), Vec::new());
	let mut is_kept = true;
	let is_look_alike = |letter: char| fold_v6(letter.encode_utf8(&mut [0; 4])) != letter.to_string();
	let mut rest = word;
	while let Some((before, group, after)) = split_group(rest) {
		output += &fold_v6(before);
		around += &fold_v6(before);
		// First what cannot be next to a hyphen.
		let (mut hyphen, mut in_order, mut letters) = ("", String::new(), String::new());
		let mut group = group.chars();
		while let Some(start) = group.next() {
			let mut next = group.clone();
			if let (Some('-'), Some(end)) = (next.next(), next.next()) {
				in_order.extend([start, '-', end]);
				group = next;
				if !end.is_ascii() {
					is_kept &= !is_look_alike(start) && !is_look_alike(end);
					// v6 saved `[у-э]` with a Latin `y`.
					let from = if start.is_ascii() && end > LAST_LATIN { LAST_LATIN } else { start };
					ranges.push(from..=end);
					let first = LOOK_ALIKES.partition_point(|(letter, _)| *letter < start);
					let look_alikes = LOOK_ALIKES[first..].iter().take_while(|(letter, _)| *letter <= end);
					letters.extend(look_alikes.map(|(_, latin)| *latin).filter(|latin| latin.len() == 1));
				}
			} else if start == '-' {
				hyphen = "-";
			} else {
				push_v6(&mut letters, start);
			}
		}
		let mut letters = letters.chars().filter(|letter| *letter != '-').collect::<Vec<_>>();
		letters.sort_unstable();
		letters.dedup();
		output.extend(["[", hyphen, &in_order, &String::from_iter(letters), "]"]);
		rest = after;
	}
	output += &fold_v6(rest);
	around += &fold_v6(rest);
	(!ranges.is_empty()).then_some(Spread { word: output, around, ranges, is_kept })
}

/// Whether it would match every message, or every one with a space.
fn is_empty(word: &str) -> bool {
	word.chars().all(|letter| letter == '*' || letter.is_whitespace())
}

/// The first group with something in it, and what is around it.
fn split_group(word: &str) -> Option<(&str, &str, &str)> {
	word.match_indices('[').find_map(|(start, _)| {
		let (group, after) = word[start + 1..].split_once(']')?;
		(!group.is_empty()).then_some((&word[..start], group, after))
	})
}

/// The letters and emojis of a group.
fn parts(group: &str) -> Vec<&str> {
	let mut parts = Vec::new();
	let mut rest = group;
	while let Some(letter) = rest.chars().next() {
		let emoji = EMOJI.find(rest).filter(|emoji| emoji.start() == 0);
		let (part, after) = rest.split_at(emoji.map_or(letter.len_utf8(), |emoji| emoji.end()));
		parts.push(part);
		rest = after;
	}
	parts
}

/// Whether the matcher would see more than one letter in it.
fn is_emoji(part: &str) -> bool {
	part.encode_utf16().nth(1).is_some()
}

#[cfg(test)]
fn finds(word: &str, text: &str) -> bool {
	!Words::compile([word].into_iter()).find(text).unwrap().is_empty()
}

/// Each line has a word as someone writes it, the same as v6 saved it, a text,
/// and whether v6 finds the word there.
#[test]
fn finds_what_v6_finds() {
	let english = "Hello everybody, is this OK? We are playing at 8 tonight, zzz. The café is naïve";
	for line in include_str!("../data/words-v6.tsv").lines() {
		let [word, saved, text, is_found] = line.split('\t').collect::<Vec<_>>()[..] else { panic!("{line}") };
		assert_eq!(fold_v6(word), saved);
		assert_eq!(check_word(word), Ok(()), "{word}");
		for word in [word, saved] {
			assert!(finds(word, text) || is_found == "false", "{word} is in {text}");
			assert!(!finds(word, english), "{word} is not English");
		}
	}
}

#[test]
fn finds_more_than_v6() {
	for (word, text) in [
		("*вода*", "ВОДА"),
		("bad", "ḃɑԁ"),
		("*[а-я]*", "она"),
		("*[א-ת]*", "שלום"),
		("*[ا-ي]*", "سلام"),
		("*[ก-ฮ]*", "มี"),
		("*[Ā-ſ]*", "ő"),
		("*гор[а-я]д*", "горoд"),
		("[а-в]ода", "Вода!"),
	] {
		assert_eq!(check_word(word), Ok(()), "{word}");
		assert!(finds(word, text), "{word} is in {text}");
	}
	for (word, text) in [
		("*[а-я]*", "Hello everybody, café"),
		("*[ก-ฮ]*", "Hello everybody, café"),
		("[а-в]ода", "года"),
		("มี", "ม้า"),
		("*lo*", "اه"),
		("*´*", "a b – c"),
	] {
		assert!(!finds(word, text), "{word} is not in {text}");
	}
	// One that cannot be used does not take others with it.
	let words = Words::compile(["*[a-R]*", "**", "bad"].into_iter());
	assert_eq!(words.find("é bad bad"), Ok(vec![3..6, 7..10]));
	assert_eq!(check_word("*[ ]*"), Err(WordProblem::Empty));
	assert_eq!(check_word("*[я-а]*"), Err(WordProblem::Range));
	assert!(finds("*[y-э]*", "hey") && !finds("*[y-э]*", "café"));
	assert!(is_same_word("KoT", "кот") && !is_same_word("*[a-R]*", "*[а-я]*"));
}
