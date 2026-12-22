//! What blocked words mean before the matcher reads them.
//!
//! The matcher sees most emojis as two letters or more. In a group such as
//! `[😀😁]`, one of them would match many other emojis, so those words become one
//! word for each emoji.
//!
//! Look-alike letters are the same letter, in the words and in the text. The
//! lists from v6 have the words as its own table wrote them, such as `KoT` for
//! `кот`, so that table is used as well.

use std::{collections::HashMap, ops::Range, sync::LazyLock};

use unicode_normalization::char::is_combining_mark;
use word_match::{BudgetExceeded, DEFAULT_BUDGET, Mode, WordErrorCode, WordSet, fold_confusables};

use crate::filters::EMOJI;

/// How many words one can become.
const READINGS: usize = 64;
/// How many letters a range such as `[а-я]` can have.
const LETTERS: usize = 256;
/// How many words are found in a text.
const FOUND: usize = 25;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WordProblem {
	/// It has nothing to look for, such as `**`.
	Empty,
	/// It has a range such as `[z-a]` or `[😀-😁]`.
	Range,
}

/// Checks a word that someone wants to block.
pub fn check_word(word: &str) -> Result<(), WordProblem> {
	if is_empty(word) {
		return Err(WordProblem::Empty);
	}
	let compiled = WordSet::compile([word], Mode::V6, DEFAULT_BUDGET);
	match compiled.errors.first().map(|error| error.code) {
		Some(WordErrorCode::ReversedRange) => Err(WordProblem::Range),
		Some(_) => Err(WordProblem::Empty),
		None if readings(word).is_none() => Err(WordProblem::Range),
		None => Ok(()),
	}
}

/// Whether two entries of a list block the same, so that `кот` is found where
/// v6 saved it as `KoT`.
pub fn is_same_word(a: &str, b: &str) -> bool {
	let key = |word: &str| fold_v6(&word.to_lowercase()).to_lowercase();
	key(a) == key(b)
}

/// The blocked words of a guild.
#[derive(Debug)]
pub(crate) struct Words {
	/// With letters that are from ASCII or look like them, as most words.
	latin: WordSet,
	/// With letters that look like no Latin one.
	other: WordSet,
	/// For texts read with v6's table.
	v6: WordSet,
}

impl Words {
	/// Leaves out the words that cannot be used, which older settings may have.
	pub fn compile<'a>(words: impl Iterator<Item = &'a str>) -> Self {
		let (mut latin, mut other, mut v6) = (Vec::new(), Vec::new(), Vec::new());
		for word in words.filter_map(readings).flatten() {
			let folded = fold_confusables(&word);
			if folded.chars().any(|letter| !letter.is_ascii() && letter.is_alphanumeric()) {
				other.push(word.clone());
			} else {
				latin.push(folded.clone());
			}
			let old = fold_v6(&word);
			if old != folded {
				latin.push(old.clone());
			}
			v6.push(old);
		}
		let compile = |words: Vec<String>, mode| WordSet::compile(words, mode, DEFAULT_BUDGET).set;
		Self { latin: compile(latin, Mode::V6), other: compile(other, Mode::Native), v6: compile(v6, Mode::V6) }
	}

	/// Where the words are, in order and without overlaps.
	pub fn find(&self, text: &str) -> Result<Vec<Range<usize>>, BudgetExceeded> {
		let find = |set: &WordSet, text: &str| {
			let found = set.find_all(text, FOUND)?.into_iter();
			Ok(found.map(|found| found.start as usize..found.end as usize))
		};
		let mut found = find(&self.latin, text)?.collect::<Vec<_>>();
		if text.is_ascii() {
			return Ok(found);
		}
		if self.other.size() > 0 {
			found.extend(find(&self.other, text)?);
		}

		let mut old = String::with_capacity(text.len());
		// For each byte, the letter of the text that it comes from.
		let mut letters = Vec::with_capacity(text.len());
		for (index, letter) in text.char_indices() {
			push_v6(&mut old, letter);
			letters.resize(old.len(), index..index + letter.len_utf8());
		}
		found.extend(find(&self.v6, &old)?.map(|found| letters[found.start].start..letters[found.end - 1].end));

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
}

/// Reads look-alike letters as v6 does.
fn fold_v6(text: &str) -> String {
	text.chars().fold(String::with_capacity(text.len()), |mut output, letter| {
		push_v6(&mut output, letter);
		output
	})
}

fn push_v6(output: &mut String, letter: char) {
	static TABLE: LazyLock<HashMap<char, &str>> = LazyLock::new(|| {
		let lines = include_str!("../data/confusables-v6.txt").lines().filter(|line| !line.starts_with('#'));
		let lines = lines.filter_map(|line| line.split_once('\t'));
		lines.flat_map(|(base, letters)| letters.chars().map(move |letter| (letter, base))).collect()
	});
	if letter.is_ascii() {
		output.push(letter);
	} else if !is_combining_mark(letter) {
		match TABLE.get(&letter) {
			Some(base) => output.push_str(base),
			None => output.push(letter),
		}
	}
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
				if is_emoji(start) || is_emoji(end) {
					return None;
				}
				let (start, end) = (start.min(end), start.max(end));
				if start.is_ascii() && end.is_ascii() {
					letters.extend([start, "-", end]);
				} else {
					// Its ends may look like letters that are far apart.
					let range = start.chars().next()?..=end.chars().next()?;
					if range.clone().count() > LETTERS {
						return None;
					}
					letters.extend(range);
				}
				index += 3;
				continue;
			}
			if is_emoji(part) {
				// Many emojis have it, and the matcher skips it in the text.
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
	readings.iter_mut().for_each(|reading| reading.push_str(rest));
	Some(readings)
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

#[test]
fn finds_letters_of_every_script() {
	let find = |words: &[&str], text: &str| {
		let found = Words::compile(words.iter().copied()).find(text).unwrap();
		found.into_iter().map(|range| text[range].to_owned()).collect::<Vec<_>>()
	};
	for word in ["café", "coño", "gör", "кот", "сука", "жир", "straße", "안녕", "שלום", "[а-в]ода", "👍🏽"]
	{
		assert_eq!(find(&[word], &format!("é {word}, x").replace("[а-в]", "в")).len(), 1, "{word}");
	}
	assert_eq!(find(&["café"], "Cafe\u{301} CAFÉ cafe"), ["Cafe", "CAFÉ", "cafe"]);
	assert_eq!(find(&["кот"], "КОТ, котик, скот"), ["КОТ"]);
	assert_eq!(find(&["*кот*"], "скотина"), ["кот"]);
	// As v6 saved them.
	assert_eq!(find(&["KoT", "cyKa", "cono"], "кот СУКА coño kot"), ["кот", "СУКА", "coño", "kot"]);
	assert_eq!(find(&["жNp"], "жир"), ["жир"]);
	assert!(find(&["[а-в]"], "г z").is_empty());

	assert!(is_same_word("кот", "KoT") && is_same_word("café", "cafe") && !is_same_word("кот", "кит"));
	assert_eq!(check_word("[\u{4E00}-\u{9FFF}]"), Err(WordProblem::Range));
}
