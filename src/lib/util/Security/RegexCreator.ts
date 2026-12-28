import { bidirectionalReplace } from '#utils/common/comparators';

export const kWordStartBoundary = String.raw`(?<=^|\W)`;
export const kWordEndBoundary = String.raw`(?=$|\W)`;
export const kWordBoundaryWildcard = '*';
export const kWordReplacer = /.(?=(.)?)/g;
export const kRegExpSymbols = /[-/\\^$*+?.()|[\]{}]/;
export const kPatternGroupReplacer = /\[([^\]]+)\](?=(.)?)/g;
export const kGroupRangeReplacer = /(.)-(.)/g;

export const enum WordBoundary {
	None,
	Start,
	End,
	Both
}

/**
 * Creates a pattern that matches any of the words, or an empty string if there is nothing to match.
 * @param words The words, the ones that cannot be used are left out.
 */
export function create(words: readonly string[]) {
	const noBoundArray: string[] = [];
	const startBoundArray: string[] = [];
	const endBoundArray: string[] = [];
	const bothBoundArray: string[] = [];

	for (const word of words.filter(isValidWord)) {
		const boundaries = processWordBoundaries(word);
		switch (boundaries) {
			case WordBoundary.None:
				noBoundArray.push(processWordPatternsWithGroups(word));
				break;
			case WordBoundary.Start:
				startBoundArray.push(processWordPatternsWithGroups(word.slice(1)));
				break;
			case WordBoundary.End:
				endBoundArray.push(processWordPatternsWithGroups(word.slice(0, -1)));
				break;
			case WordBoundary.Both:
				bothBoundArray.push(processWordPatternsWithGroups(word.slice(1, -1)));
				break;
		}
	}

	const patterns: string[] = [];
	if (noBoundArray.length !== 0) patterns.push(`${kWordStartBoundary}(?:${noBoundArray.join('|')})${kWordEndBoundary}`);
	if (startBoundArray.length !== 0) patterns.push(`(?:${startBoundArray.join('|')})${kWordEndBoundary}`);
	if (endBoundArray.length !== 0) patterns.push(`${kWordStartBoundary}(?:${endBoundArray.join('|')})`);
	if (bothBoundArray.length !== 0) patterns.push(`(?:${bothBoundArray.join('|')})`);

	return patterns.join('|');
}

// A word with nothing but wildcards and spaces would match most messages.
//
// RegExp throws if a range is reversed. Do not swap its ends, as `[а-я]` is saved as `[a-R]`, and `[R-a]` would match most
// messages in English. The ranges of emoji have the same problem.
export function isValidWord(word: string) {
	const start = word.startsWith(kWordBoundaryWildcard) ? 1 : 0;
	const end = word.endsWith(kWordBoundaryWildcard) ? -1 : undefined;
	if (word.slice(start, end).trim() === '') return false;

	try {
		new RegExp(processWordPatternsWithGroups(word));
		return true;
	} catch {
		return false;
	}
}

export function processWordBoundaries(word: string) {
	const starts = word.startsWith(kWordBoundaryWildcard);
	const ends = word.endsWith(kWordBoundaryWildcard);

	return starts
		? // Starts and end?
			ends
			? // Starts and ends
				WordBoundary.Both
			: // Only starts
				WordBoundary.Start
		: // Ends?
			ends
			? // Ends with wildcard
				WordBoundary.End
			: // Does not have wildcards
				WordBoundary.None;
}

export function processWordPatternsWithGroups(word: string) {
	return bidirectionalReplace(kPatternGroupReplacer, word, {
		onMatch: (match) => `${processGroup(match[1])}+${match[2] ? '\\W*' : ''}`,
		outMatch: (match, _, next) => `${processWordPattern(match)}${next === word.length ? '' : '\\W*'}`
	}).join('');
}

export function processGroup(group: string) {
	const output = bidirectionalReplace(kGroupRangeReplacer, group, {
		// Given a-b
		// If a === b
		onMatch: (match) =>
			match[1] === match[2]
				? // and a === -
					match[1] === '-'
					? // then optimize to -
						'\\-'
					: // else optimize to a-
						`${processLetter(match[1])}\\-`
				: // otherwise a-b
					`${processLetter(match[1])}-${processLetter(match[2])}`,
		outMatch: (match) => [...match].map(processLetter).join('')
	});

	return `[${output.join('')}]`;
}

export function processWordPattern(word: string) {
	return word.replace(kWordReplacer, (letter, nextWord) => `${processLetter(letter)}+${nextWord ? '\\W*' : ''}`);
}

export function processLetter(letter: string) {
	return kRegExpSymbols.test(letter) ? `\\${letter}` : letter;
}
