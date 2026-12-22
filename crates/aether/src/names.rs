//! Names that are hard to type, or that put their member at the top of the list.

use twilight_model::guild::Member;
use unicode_normalization::UnicodeNormalization;
use word_match::fold_confusables;

use crate::render::shorten;

/// What a name starts with that was moved down. It is below every letter.
const MARK: &str = "🠷";
const MAXIMUM_NAME: usize = 32;
/// How many letters of another font a name needs to be cleaned. One is often a
/// symbol, as in `Ⓐ`.
const FANCY: usize = 2;

const SMALL_CAPITALS: &str = "ᴀʙᴄᴅᴇɢʜɪᴊᴋʟᴍɴᴏᴘʀᴛᴜᴠᴡʏᴢ";
const SMALL_CAPITALS_AS_ASCII: &[u8] = b"abcdeghijklmnoprtuvwyz";

/// The name that Discord shows for a member.
pub fn shown(member: &Member) -> &str {
	let user = &member.user;
	member.nick.as_ref().or(user.global_name.as_ref()).unwrap_or(&user.name)
}

/// The name below the others, or `None` when it does not start with a special
/// character.
pub fn lower(name: &str) -> Option<String> {
	let first = name.chars().next().filter(|first| *first < 'A' && !first.is_ascii_digit())?;
	Some(shorten(&format!("{MARK}{}", &name[first.len_utf8()..]), MAXIMUM_NAME))
}

/// The name in letters that anyone can type, or `None` when it is fine. Names in
/// other scripts are. `username` replaces one that nobody can see.
pub fn clean(name: &str, username: &str) -> Option<String> {
	// Composed, so that the accents of a letter count as part of it.
	let name = &*name.nfc().collect::<String>();
	let is_fancy = name.chars().filter(|c| plain(*c).is_some()).count() >= FANCY;
	let mut cleaned = String::with_capacity(name.len());
	let mut previous = None;
	let mut marks = 0;
	let mut is_replaced = false;
	for c in name.chars().filter(|c| !is_invisible(*c)) {
		// It asks for the emoji of a letter that is gone.
		if c == '\u{FE0F}' && is_replaced {
			continue;
		}
		if is_mark(c) {
			marks += 1;
			// One is an accent. A keycap is an emoji.
			let is_fine = if is_drawn_over(c) {
				c == '\u{20E3}'
					&& previous.is_some_and(|c: char| c.is_ascii_digit() || matches!(c, '#' | '*' | '\u{FE0F}'))
			} else {
				marks == 1
			};
			if !is_fine {
				continue;
			}
		} else {
			marks = 0;
		}
		previous = Some(c);
		let letter = plain(c).filter(|_| is_fancy);
		is_replaced = letter.is_some();
		cleaned.push(letter.unwrap_or(c));
	}
	let cleaned = cleaned.split(' ').map(one_script).collect::<Vec<_>>().join(" ");
	let cleaned = if cleaned.trim().is_empty() { username } else { cleaned.trim() };
	(cleaned != name).then(|| shorten(cleaned, MAXIMUM_NAME))
}

/// The letter or digit that a character only shows in another font.
fn plain(c: char) -> Option<char> {
	if c.is_ascii() || matches!(c, 'ª' | 'º' | '²' | '³' | '¹' | '\u{2070}'..='\u{2089}') {
		return None;
	}
	if let Some(index) = SMALL_CAPITALS.chars().position(|small| small == c) {
		return Some(SMALL_CAPITALS_AS_ASCII[index].into());
	}
	// White letters on black circles and squares.
	if let '\u{1F150}'..='\u{1F169}' | '\u{1F170}'..='\u{1F189}' = c {
		return char::from_u32((u32::from(c) - 0x1_F150) % 32 + u32::from('A'));
	}
	let mut parts = c.nfkc();
	parts.next().filter(|part| part.is_ascii_alphanumeric() && parts.next().is_none())
}

/// A Latin word without the few letters of other alphabets that look the same.
/// When in doubt, it stays as it is.
fn one_script(word: &str) -> String {
	let letters = word.chars().filter(|c| c.is_alphabetic());
	let (latin, others) = letters.partition::<Vec<_>, _>(|c| c.is_ascii() || is_latin(*c));
	if others.is_empty() || latin.len() <= others.len() || !others.iter().all(|c| has_twins(*c)) {
		return word.to_owned();
	}
	let folded =
		word.chars().map(|c| if has_twins(c) { fold_confusables(c.encode_utf8(&mut [0; 4])) } else { c.into() });
	let folded = folded.collect::<String>();
	// Some letters look like none.
	if folded.contains(has_twins) { word.to_owned() } else { folded }
}

fn is_latin(c: char) -> bool {
	matches!(c, '\u{AA}'..='\u{24F}' | '\u{1E00}'..='\u{1EFF}')
}

/// Whether many letters of its alphabet look like Latin ones: Greek, Cyrillic,
/// Armenian and Cherokee.
fn has_twins(c: char) -> bool {
	matches!(c, '\u{370}'..='\u{3FF}' | '\u{400}'..='\u{52F}' | '\u{531}'..='\u{586}' | '\u{13A0}'..='\u{13FF}' | '\u{AB70}'..='\u{ABBF}')
}

/// The marks that go on any letter, not those that a script needs.
fn is_mark(c: char) -> bool {
	matches!(c, '\u{300}'..='\u{36F}' | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}')
}

/// The marks that strike a letter out or enclose it.
fn is_drawn_over(c: char) -> bool {
	matches!(c, '\u{334}'..='\u{338}' | '\u{20D0}'..='\u{20FF}')
}

/// Characters that show nothing. Joiners and the direction of a script do
/// something.
fn is_invisible(c: char) -> bool {
	matches!(
		c,
		'\u{AD}' | '\u{34F}' | '\u{115F}' | '\u{1160}' | '\u{180E}' | '\u{200B}' | '\u{202A}'..='\u{202E}'
			| '\u{2060}'..='\u{206F}' | '\u{2800}' | '\u{3164}' | '\u{FEFF}' | '\u{FFA0}'
	)
}

#[test]
fn moves_names_down() {
	assert_eq!(lower("!Moss").as_deref(), Some("🠷Moss"));
	assert_eq!(lower("Moss"), None);
	assert_eq!(lower("1Moss"), None);
	assert_eq!(lower("Éire"), None);
	assert_eq!(lower(&"!".repeat(32)).map(|name| name.encode_utf16().count()), Some(32));
}

#[test]
fn cleans_names() {
	for (name, cleaned) in [
		("𝓕𝓪𝓷𝓬𝔂 𝟙", "Fancy 1"),
		("ᴍᴏss", "moss"),
		("🅼🅾🆂🆂 🅜🅞🅢🅢", "MOSS MOSS"),
		("Ｍｏｓｓ", "Moss"),
		("Аdmіn", "Admin"),
		("🅰️🅱️", "AB"),
		("M̶o̶s̶s̶", "Moss"),
		("M̷̧̛ͯo̵̍͝s̸͊s", "Moss"),
		("Mo\u{200B}ss", "Moss"),
		("\u{3164}", "username"),
	] {
		assert_eq!(clean(name, "username").as_deref(), Some(cleaned));
	}
	for name in [
		"Moss",
		"Иван",
		"Иван Ivan",
		"Éire",
		"Łukasz",
		"Nguyễn Văn",
		"Ελένη",
		"ㅋㅋㅋ",
		"ﾓｽ",
		"नमस्ते",
		"สวัสดี",
		"مرحبا",
		"Moss™",
		"Ⓐ",
		"🅱️oss",
		"E=mc²",
		"👨‍👩‍👧 1️⃣",
		"🌸",
		"Moss-Яна",
		"Sаша",
		"Kimㅇㅇ",
		"Mаша",
		"Dж",
		"e\u{301}",
		"Nguye\u{302}\u{303}n",
	] {
		assert_eq!(clean(name, "username"), None, "{name}");
	}
}
