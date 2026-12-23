//! Finds blocked words with the rules of v6, which the saved lists are made for.
//!
//! v6 replaces look-alike letters with Latin ones, in the words and in the text,
//! and saves the words that way: `кот` is `KoT`. The same search then looks at
//! up to three more readings of a text, which only add to what v6 finds:
//!
//! - In lower case, as v6 only knows some of the capitals of other scripts.
//! - With more look-alike letters, for words of three Latin letters or more.
//! - For ranges of other scripts such as `[а-я]`, only what has a letter of the
//!   range. With look-alikes, it has most of the Latin letters, and letters of
//!   any script look like those.
//!
//! The matcher sees most emojis as two letters or more. In a group such as
//! `[😀😁]`, one of them would match many other emojis, so those words become one
//! word for each emoji.

use std::{
	collections::{BTreeMap, HashMap},
	ops::{Range, RangeInclusive},
	sync::LazyLock,
	time::{Duration, Instant},
};

use regex::Regex;
use word_match::{BudgetExceeded, DEFAULT_BUDGET, Mode, WordErrorCode, WordMatch, WordSet, fold_confusables};

use crate::filters::EMOJI;

/// How many words one can become.
const READINGS: usize = 64;
/// How many words are found in a text.
const FOUND: usize = 25;
/// How many letters are too few to look for more look-alikes. They would be in
/// many words of other scripts.
const SHORT: usize = 2;
/// How long looking for more may take, once the budget of one search is spent.
/// A debug build takes many times as long.
const LONGEST: Duration = Duration::from_millis(if cfg!(debug_assertions) { 1000 } else { 30 });
/// The length of the pieces of a text that takes too long as a whole.
const PIECE: usize = 256;
/// The end of the usual Latin letters.
const LAST_LATIN: char = '\u{24F}';

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WordProblem {
	/// It has nothing to look for, such as `**`, or would find every space.
	Empty,
	/// It has a range such as `[z-a]` or `[😀-😁]`. v6 made `[a-R]` of `[а-я]`,
	/// and nothing says what it was.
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
	let is_unused = words.words.size() == 0 && words.ranges.iter().all(|ranges| ranges.words.size() == 0);
	let finds_spaces = words.find("  \u{A0} ").is_ok_and(|found| !found.is_empty());
	if is_unused || finds_spaces { Err(WordProblem::Empty) } else { Ok(()) }
}

/// Whether two entries of a list block the same, so that `кот` is found where
/// v6 saved it as `KoT`.
pub fn is_same_word(a: &str, b: &str) -> bool {
	let key = |word: &str| fold_v6(&word.to_lowercase()).to_lowercase();
	// The `[a-R]` that v6 made of `[а-я]` blocks nothing.
	key(a) == key(b) && readings(a).is_some() == readings(b).is_some()
}

/// The blocked words of a guild.
#[derive(Debug)]
pub(crate) struct Words {
	/// As v6 has them.
	words: WordSet,
	/// Those with ranges of other scripts, by script, so that those of one do not
	/// get in the way of another.
	ranges: Vec<RangeWords>,
}

/// Words with ranges of one script, with the look-alikes of each range.
#[derive(Debug)]
struct RangeWords {
	words: WordSet,
	/// The ranges of each word.
	own: Vec<Vec<RangeInclusive<char>>>,
	/// The letters that a part of a text needs one of to be read, in order.
	letters: Vec<RangeInclusive<char>>,
}

impl Words {
	/// Leaves out the words that cannot be used, which older settings may have.
	pub fn compile<'a>(list: impl Iterator<Item = &'a str>) -> Self {
		let mut words = Vec::new();
		let mut ranges = BTreeMap::<Vec<u32>, Vec<Spread>>::new();
		for word in list.filter_map(readings).flatten() {
			let old = fold_v6(&word);
			if let Some(spread) = spread(&word) {
				// v6 makes Latin letters of such a range. Then only a letter next to
				// it can keep it from matching English.
				let is_safe = spread.is_kept || has_other_letter(&fold_v6(&spread.around));
				ranges
					.entry(spread.ranges.iter().map(|range| script(*range.end())).collect())
					.or_default()
					.push(spread);
				if !is_safe {
					continue;
				}
			}
			if !is_empty(&old) {
				words.push(old);
			}
		}
		Self { words: compile(words), ranges: ranges.into_values().map(RangeWords::new).collect() }
	}

	/// Where the words are, in order and without overlaps.
	pub fn find(&self, text: &str) -> Result<Vec<Range<usize>>, BudgetExceeded> {
		let mut search = Search { started: Instant::now(), is_cut: false, found: Vec::new() };
		let old = Reading::new(text, |letter, output| push_v6(output, letter));
		search.run(&old, &self.words, FOUND, |_| true);
		if !text.is_ascii() {
			self.find_more(text, &old, &mut search);
		}
		let Search { is_cut, mut found, .. } = search;
		if is_cut && found.is_empty() {
			return Err(BudgetExceeded);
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
	fn find_more(&self, text: &str, old: &Reading, search: &mut Search) {
		let lower =
			Reading::new(text, |letter, output| letter.to_lowercase().for_each(|letter| push_v6(output, letter)));
		if lower.text.to_lowercase() != old.text.to_lowercase() {
			search.run(&lower, &self.words, FOUND, |_| true);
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
			let is_long = |found: &WordMatch| {
				let found = &more.text[found.start as usize..found.end as usize];
				found.is_ascii() && found.bytes().filter(u8::is_ascii_alphanumeric).count() > SHORT
			};
			// Short ones do not count, but must not hide the others.
			search.run(&more, &self.words, 10 * FOUND, is_long);
		}

		for ranges in &self.ranges {
			ranges.find(text, search);
		}
	}
}

fn compile(words: impl IntoIterator<Item = impl AsRef<str>>) -> WordSet {
	WordSet::compile(words, Mode::Folded, DEFAULT_BUDGET).set
}

impl RangeWords {
	fn new(words: Vec<Spread>) -> Self {
		let around =
			words.iter().flat_map(|word| word.around.chars().chain(word.single.chars())).map(|letter| letter..=letter);
		let around = around.filter(|letter| has_other_letter(letter.start().encode_utf8(&mut [0; 4])));
		let mut letters = words.iter().flat_map(|word| word.ranges.iter().cloned()).chain(around).collect::<Vec<_>>();
		letters.sort_unstable_by_key(|range| *range.start());
		letters.dedup_by(|next, previous| {
			let is_shared = next.start() <= previous.end();
			if is_shared {
				*previous = *previous.start()..=*previous.end().max(next.end());
			}
			is_shared
		});
		let set = compile(words.iter().map(|word| &word.word));
		Self { words: set, own: words.into_iter().map(|word| word.ranges).collect(), letters }
	}

	fn find(&self, text: &str, search: &mut Search) {
		if !has_letter(text, &self.letters) {
			return;
		}
		let mut reading = Reading::default();
		for part in text.split_inclusive(char::is_whitespace) {
			let is_read = has_letter(part, &self.letters);
			for letter in part.chars() {
				reading.push(letter, |letter, output| match letter {
					_ if is_read => letter.to_lowercase().for_each(|letter| push_v6(output, letter)),
					// It is no word, and no gap in one.
					_ if letter.is_alphanumeric() => output.push('_'),
					_ => output.push(if letter.is_ascii() { letter } else { ' ' }),
				});
			}
		}
		// The rest of a part can be of another script.
		let is_own = |found: &WordMatch| {
			let origin = reading.origin(found.start as usize..found.end as usize);
			has_letter(&text[origin], &self.own[found.word_index as usize])
		};
		search.run(&reading, &self.words, 10 * FOUND, is_own);
	}
}

/// Whether a text has a letter of the ranges, or a capital of one.
fn has_letter(text: &str, ranges: &[RangeInclusive<char>]) -> bool {
	let mut letters = text.chars().flat_map(|letter| std::iter::once(letter).chain(letter.to_lowercase()));
	letters.any(|letter| !letter.is_ascii() && ranges.iter().any(|range| range.contains(&letter)))
}

/// A number for the script of a letter. Large ones have one for each part.
fn script(letter: char) -> u32 {
	let code = match letter {
		'\u{3400}'..='\u{9FFF}' => 0x3400,
		'\u{AC00}'..='\u{D7FF}' => 0xAC00,
		_ => u32::from(letter),
	};
	code >> 7
}

/// What is found in the readings of a text.
struct Search {
	started: Instant,
	/// Whether something may be left to find.
	is_cut: bool,
	found: Vec<Range<usize>>,
}

impl Search {
	fn run(&mut self, reading: &Reading, words: &WordSet, limit: usize, is_wanted: impl Fn(&WordMatch) -> bool) {
		if words.size() == 0 {
			return;
		}
		let mut add = |start: usize, found: Vec<WordMatch>| {
			let found = found.into_iter().map(|found| WordMatch {
				start: found.start + start as u32,
				end: found.end + start as u32,
				..found
			});
			let found = found.filter(&is_wanted);
			self.found.extend(found.map(|found| reading.origin(found.start as usize..found.end as usize)));
		};
		if !self.is_cut {
			if let Ok(found) = words.find_all(&reading.text, limit) {
				self.is_cut = self.started.elapsed() > LONGEST;
				return add(0, found);
			}
			self.is_cut = true;
		}
		// A word that goes on in the next piece is not found, but one piece cannot
		// take the time of the others.
		let mut start = 0;
		while start < reading.text.len() && self.started.elapsed() < LONGEST {
			let end = piece_end(&reading.text, start);
			if let Ok(found) = words.find_all(&reading.text[start..end], limit) {
				add(start, found);
			}
			start = end;
		}
	}
}

/// Where a piece of a text can end without a new border of a word.
fn piece_end(text: &str, start: usize) -> usize {
	let is_word = |letter: char| letter.is_ascii_alphanumeric() || letter == '_';
	let least = text.ceil_char_boundary(start + PIECE);
	let rest = || text[least..].char_indices();
	let space = rest().take_while(|(index, _)| *index < PIECE).find(|(_, letter)| letter.is_whitespace());
	let end = space.or_else(|| {
		let mut previous = true;
		rest().find(|(_, letter)| !std::mem::replace(&mut previous, is_word(*letter)) && !previous)
	});
	end.map_or(text.len(), |(index, _)| least + index)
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

/// The words to look for instead of one, or `None` if it cannot be used.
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
				if is_emoji(start) || is_emoji(end) || start > end {
					return None;
				}
				letters.extend([start, "-", end]);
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

/// A word with ranges of other scripts.
struct Spread {
	/// With the Latin letters that look like each letter of the ranges.
	word: String,
	/// What is not in a group.
	around: String,
	/// What is in a group, but not in a range.
	single: String,
	ranges: Vec<RangeInclusive<char>>,
	/// v6 leaves the ranges as they are.
	is_kept: bool,
}

/// `None` if the word has no range of another script.
fn spread(word: &str) -> Option<Spread> {
	let (mut output, mut around, mut single, mut ranges) = (String::new(), String::new(), String::new(), Vec::new());
	let mut is_kept = true;
	let is_look_alike = |letter: char| fold_v6(letter.encode_utf8(&mut [0; 4])) != letter.to_string();
	let mut rest = word;
	while let Some((before, group, after)) = split_group(rest) {
		output += &fold_v6(before);
		around += before;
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
				single.push(start);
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
	around += rest;
	(!ranges.is_empty()).then_some(Spread { word: output, around, single, ranges, is_kept })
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
	for word in ["[z-a]", "*[р-с]*", "*[p-c]*", "x[9-7]"] {
		assert!(check_word(word).is_ok() == (word == "*[р-с]*") && !finds(word, "hello everyone x8 b"), "{word}");
	}
	// One that cannot be used does not take others with it.
	let words = Words::compile(["*[a-R]*", "**", "bad"].into_iter());
	assert_eq!(words.find("é bad bad"), Ok(vec![3..6, 7..10]));
	assert_eq!(check_word("*[ ]*"), Err(WordProblem::Empty));
	assert_eq!(check_word("*[я-а]*"), Err(WordProblem::Range));
	assert!(finds("*[y-э]*", "hey") && !finds("*[y-э]*", "café"));
	assert!(is_same_word("KoT", "кот") && !is_same_word("*[a-R]*", "*[а-я]*"));
}

#[test]
fn ranges_only_find_their_own_script() {
	let ranges = [
		("*[ا-ي]*", "ar"),
		("*[א-ת]*", "he"),
		("*[а-я]*", "ru uk"),
		("*[а-яґєії]*", "ru uk"),
		("*[а-я][а-я]*", "ru uk"),
		("*[अ-ह]*", "hi"),
		("*[ก-ฮ]*", "th"),
		("*[가-힣]*", "ko"),
		("*[一-龥]*", "zh ja"),
		("*[α-ω]*", "el"),
		("*[ぁ-ゖ]*", "ja"),
	];
	let texts = [
		("ar", "مرحبا بالجميع، كيف حالكم اليوم؟ السعر ١٥ €"),
		("he", "שלום לכולם, מה שלומכם היום? זה עולה 15 ₪"),
		("ru", "Привет всем, как дела? Билет стоит 15 ₽ ❤️"),
		("uk", "Привіт усім, як справи? Їжа коштує 15 ₴ 🎉"),
		("hi", "सभी को नमस्ते, आप कैसे हैं? इसकी कीमत ₹15 है।"),
		("th", "สวัสดีทุกคน วันนี้เป็นอย่างไรบ้าง ราคา 15 ฿"),
		("ko", "여러분 안녕하세요, 오늘 어때요? 가격은 ₩15 입니다."),
		("zh", "大家好,今天怎么样?票价是¥15。"),
		("ja", "みなさんこんにちは、今日はどうですか?チケットは15円です。"),
		("el", "Γεια σε όλους, τι κάνετε; Κοστίζει 15 €"),
		("hy", "Բարև բոլորին, ինչպես եք այսօր։ Գինը 15 ֏ է"),
		("ka", "გამარჯობა ყველას, როგორ ხართ დღეს? ფასი 15 ₾"),
		("vi", "Chào mọi người, hôm nay thế nào? Giá là 15 ₫"),
		(
			"en",
			"The café ticket is €15, £12 or $20 – I love you ❤️ ❌ wrong answer ✅ ™ ½ № ℹ️ 🅰️ Ⓜ️ 🇫🇷 ¯\\_(ツ)_/¯ ♂ → ∞",
		),
	];
	let all = Words::compile(ranges.iter().map(|(word, _)| *word));
	for (language, text) in texts {
		for (word, languages) in ranges {
			assert_eq!(finds(word, text), languages.contains(language), "{word} in {text}");
			let mixed = format!("{text} iPhone15{}", text.split(' ').next().unwrap());
			assert_eq!(finds(word, &mixed), languages.contains(language), "{word} in {mixed}");
		}
		let is_found = ranges.iter().any(|(_, languages)| languages.contains(language));
		assert_eq!(!all.find(text).unwrap().is_empty(), is_found, "{text}");
	}
	let words = ["*[一-龥]*", "*[а-в]*", "*пид[а-я]р*", "*[ก-ฮ]*"];
	let find = |text| Words::compile(words.into_iter()).find(text).unwrap();
	assert_eq!(find("this is a пидoр ok").first(), Some(&(10..19)));
}

#[test]
fn keeps_what_it_found_when_it_takes_too_long() {
	let letter = |index: u32| char::from_u32(0x430 + index % 32).unwrap();
	let list = (0..500).map(|index| String::from_iter(['ж', letter(index), letter(index / 32), 'ю']));
	let list = list.chain(["жлоб".to_owned()]).collect::<Vec<_>>();
	let words = Words::compile(list.iter().map(|word| &**word));
	let dots = ".".repeat(3900);
	for text in [format!("жлоб ж{dots}"), format!("ж{dots} жлоб")] {
		assert_eq!(words.words.find_all(&fold_v6(&text), FOUND), Err(BudgetExceeded));
		let found = words.find(&text).unwrap();
		assert_eq!(found.iter().map(|found| &text[found.clone()]).collect::<Vec<_>>(), ["жлоб"]);
	}
}
