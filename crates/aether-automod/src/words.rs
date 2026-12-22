//! What blocked words mean before the matcher reads them.
//!
//! The matcher sees most emojis as two letters or more. In a group such as
//! `[😀😁]`, one of them would match many other emojis, so those words become one
//! word for each emoji.
//!
//! Look-alike letters are the same letter, in the words and in the text. The
//! lists from v6 have the words as its own table wrote them, such as `KoT` for
//! `кот`, so that table is used as well. A range such as `[а-я]` is only about
//! the letters that the text really has: with look-alikes, it would have most of
//! the Latin ones.

use std::{
	collections::HashMap,
	fmt::Write,
	ops::{Range, RangeInclusive},
	sync::LazyLock,
};

use regex::{Regex, RegexBuilder};
use word_match::{BudgetExceeded, DEFAULT_BUDGET, Mode, WordErrorCode, WordSet, fold_confusables};

use crate::filters::EMOJI;

/// How many words one can become.
const READINGS: usize = 64;
/// How many words are found in a text.
const FOUND: usize = 25;
/// How many letters are too few to look for look-alikes from other scripts.
const SHORT: usize = 2;
/// How many of the words that have no look-alikes are looked for at once.
const TOGETHER: usize = 50;
/// How much memory looking for them can take, in bytes. With less, a long list is
/// slow.
const MEMORY: usize = 10 << 20;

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
	let compiled = WordSet::compile([word], Mode::V6, DEFAULT_BUDGET);
	match compiled.errors.first().map(|error| error.code) {
		Some(WordErrorCode::ReversedRange) => Err(WordProblem::Range),
		Some(_) => Err(WordProblem::Empty),
		None if readings(word).is_none() => Err(WordProblem::Range),
		None => {
			let found = Words::compile([word].into_iter()).find("\u{A0} ");
			if found.is_ok_and(|found| found.is_empty()) { Ok(()) } else { Err(WordProblem::Empty) }
		}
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
	/// For texts as they are.
	originals: Vec<Regex>,
	/// With marks that the matcher skips, such as the vowels of Thai, for texts
	/// read with v6's table.
	marked: Vec<Regex>,
}

impl Words {
	/// Leaves out the words that cannot be used, which older settings may have.
	pub fn compile<'a>(words: impl Iterator<Item = &'a str>) -> Self {
		let (mut latin, mut other, mut v6) = (Vec::new(), Vec::new(), Vec::new());
		let (mut originals, mut marked) = (Vec::new(), Vec::new());
		for Reading { word, range } in words.filter_map(readings).flatten() {
			let (folded, old) = (fold_confusables(&word), fold_v6(&word));
			// Some symbols look like a space.
			if range != Letters::Ascii || is_empty(&folded) || is_empty(&old) {
				originals.push(pattern(&word, range));
				continue;
			}
			if old.chars().any(|letter| fold_confusables(letter.encode_utf8(&mut [0; 4])).is_empty()) {
				marked.push(pattern(&old, Letters::Kept));
				continue;
			}

			// A letter or two would be in many words of another script, unless v6
			// already looked for those.
			let is_ascii = |text: &str| text.chars().all(|letter| letter.is_ascii() || !letter.is_alphanumeric());
			let is_short = is_ascii(&folded) && folded.chars().filter(char::is_ascii_alphanumeric).count() <= SHORT;
			if is_short && !is_ascii(&old) {
				originals.push(pattern(&word, range));
				continue;
			}
			if !is_ascii(&folded) {
				other.push(word.clone());
			} else if !is_short || folded.eq_ignore_ascii_case(&old) {
				latin.push(folded.clone());
			}
			if old != folded {
				latin.push(old.clone());
			}
			// The matcher reads the text with its own table as well.
			v6.push(fold_confusables(&old));
		}
		let compile = |words: Vec<String>, mode| WordSet::compile(words, mode, DEFAULT_BUDGET).set;
		Self {
			latin: compile(latin, Mode::V6),
			other: compile(other, Mode::Native),
			v6: compile(v6, Mode::V6),
			originals: patterns(&originals),
			marked: patterns(&marked),
		}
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

		let find_patterns = |patterns: &[Regex], text: &str| {
			let found = patterns.iter().flat_map(|words| words.find_iter(text).take(FOUND));
			let found = found.map(|found| {
				// It has what is around the word.
				let is_around = |letter: char| !letter.is_alphanumeric();
				let word = found.as_str().trim_start_matches(is_around);
				if word.is_empty() {
					return found.range();
				}
				let start = found.end() - word.len();
				start..start + word.trim_end_matches(is_around).len()
			});
			found.collect::<Vec<_>>()
		};
		found.extend(find_patterns(&self.originals, text));

		let mut old = String::with_capacity(text.len());
		// For each byte, the letter of the text that it comes from.
		let mut letters = Vec::with_capacity(text.len());
		for (index, letter) in text.char_indices() {
			push_v6(&mut old, letter);
			letters.resize(old.len(), index..index + letter.len_utf8());
		}
		let in_old = find(&self.v6, &old)?.chain(find_patterns(&self.marked, &old));
		found.extend(in_old.map(|found| letters[found.start].start..letters[found.end - 1].end));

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
		match TABLE.get(&letter) {
			Some(base) => output.push_str(base),
			None => output.push(letter),
		}
	}
}

/// A word to look for.
struct Reading {
	word: String,
	range: Letters,
}

/// What the ranges of a word have.
#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
enum Letters {
	/// Only ASCII, or there are none.
	Ascii,
	/// Others, and v6 saved the range as it is.
	Kept,
	/// Others that v6 would have changed, or both kinds.
	Changed,
}

/// The words to look for instead of one, or `None` if it cannot be used. An
/// older `[z-a]` means `[a-z]`.
fn readings(word: &str) -> Option<Vec<Reading>> {
	if is_empty(word) {
		return None;
	}
	let (mut readings, mut range) = (vec![String::new()], Letters::Ascii);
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
				if !end.is_ascii() {
					let is_kept = !start.is_ascii() && fold_v6(start) == start && fold_v6(end) == end;
					range = range.max(if is_kept { Letters::Kept } else { Letters::Changed });
				}
				letters.extend([start, "-", end]);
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
	Some(readings.into_iter().map(|reading| Reading { word: reading + rest, range }).collect())
}

fn patterns(words: &[String]) -> Vec<Regex> {
	let build =
		|words: &[String]| RegexBuilder::new(&words.join("|")).case_insensitive(true).dfa_size_limit(MEMORY).build();
	words.chunks(TOGETHER).filter_map(|words| build(words).ok()).collect()
}

/// A word as a regular expression that means what the matcher does with it, but
/// with the letters as they are.
fn pattern(word: &str, range: Letters) -> String {
	/// What can be between two letters. All of `\W` would take a lot of memory.
	const GAP: &str = r"[\x00-/:-@\[-^`{-\u{A9}\u{AB}-\u{B4}\u{B6}-\u{B9}\u{BB}-\u{BF}\u{300}-\u{36F}\u{2000}-\u{206F}\u{3000}-\u{3004}]*";
	let (body, is_open) = word.strip_prefix('*').map_or((word, false), |rest| (rest, true));
	let (mut rest, is_open_after) = body.strip_suffix('*').map_or((body, false), |rest| (rest, true));
	let mut nodes = Vec::new();
	let letters = |text: &str| text.chars().map(|letter| escape(letter) + "+").collect::<Vec<_>>();
	while let Some((before, group, after)) = split_group(rest) {
		nodes.extend(letters(before));
		let (mut class, mut group) = (String::from("["), group);
		while let Some(start) = group.chars().next() {
			group = &group[start.len_utf8()..];
			let end = group.strip_prefix('-').and_then(|rest| rest.chars().next());
			let Some(end) = end else {
				class += &escape(start);
				continue;
			};
			group = &group[1 + end.len_utf8()..];
			// v6 saved `[у-э]` with a Latin `y`.
			let only = match (start, end) {
				(_, '\0'..='\x7F') => "",
				('\0'..='\x7F', '\u{250}'..) => r"&&[^\x00-\u{24F}]",
				_ => r"&&[^\x00-\x7F]",
			};
			_ = write!(class, "[{}-{}{only}]", escape(start), escape(end));
		}
		nodes.push(class + "]+");
		rest = after;
	}
	nodes.extend(letters(rest));

	// v6 only knew the words of ASCII, so it also finds others inside of longer
	// ones. The scripts from Thai on have no spaces between words anyway.
	let has_words = range != Letters::Kept && word.chars().all(|letter| letter < '\u{E00}');
	let (before, after) =
		if has_words { (r"(?:^|\W)", r"(?:$|\W)") } else { (r"(?-u:\b{start-half})", r"(?-u:\b{end-half})") };
	let (before, after) = (if is_open { "" } else { before }, if is_open_after { "" } else { after });
	format!("{before}{}{after}", nodes.join(GAP))
}

fn escape(letter: char) -> String {
	regex::escape(letter.encode_utf8(&mut [0; 4]))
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
}

#[test]
fn reads_ranges_of_other_scripts() {
	let find = |word: &str, text: &str| {
		assert_eq!(check_word(word), Ok(()), "{word}");
		!Words::compile([word].into_iter()).find(text).unwrap().is_empty()
	};
	for (range, text) in [
		("[а-я]", "она"),
		("[א-ת]", "שלום"),
		("[ا-ي]", "سلام"),
		("[ก-ฮ]", "หี"),
		("[一-龥]", "你好"),
		("[가-힣]", "안녕"),
		("[ぁ-ん]", "ひらがな"),
		("[Ā-ſ]", "ő"),
	] {
		assert!(find(&format!("*{range}*"), text), "{range}");
		assert!(!find(&format!("*{range}*"), "Hello everybody, nice SKS server – café 123"), "{range}");
	}
	assert!(find("[а-в]ода", "Вода!") && !find("[а-в]ода", "года") && !find("[а-в]ода", "водак"));
	assert!(find("*[y-э]*", "ф") && !find("*[y-э]*", "café"));
	assert!(!find("หี", "ห้อง"));
	// It looks like a Latin letter.
	assert!(find("*ߕ*", "ߛߕ") && !find("*ߕ*", "The TV"));
	// It looks like a space.
	assert!(find("*´*", "a´b") && !find("*´*", "a b – c"));
	assert_eq!(check_word("*[ ]*"), Err(WordProblem::Empty));
}
