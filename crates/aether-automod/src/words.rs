//! What blocked words mean before the matcher reads them.
//!
//! The matcher sees most emojis as two letters or more. In a group such as
//! `[😀😁]`, one of them would match many other emojis, so those words become one
//! word for each emoji.

use word_match::{DEFAULT_BUDGET, Mode, WordErrorCode, WordSet};

use crate::filters::EMOJI;

/// How many words one can become.
const READINGS: usize = 64;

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

/// Leaves out the words that cannot be used, which older settings may have.
pub(crate) fn compile<'a>(words: impl Iterator<Item = &'a str>) -> WordSet {
	WordSet::compile(words.filter_map(readings).flatten(), Mode::V6, DEFAULT_BUDGET).set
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
				letters.extend([start.min(end), "-", start.max(end)]);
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
