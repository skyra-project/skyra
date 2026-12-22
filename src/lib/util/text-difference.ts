import { escapeMarkdown } from '#utils/External/escapeMarkdown';
import { bold, strikethrough } from '@discordjs/builders';
import { diffWordsWithSpace, type Change } from 'diff';

/** The library returns `undefined` after `timeout` milliseconds, which its types do not have. */
const DiffOptions = { ignoreCase: false, timeout: 15 };

/** The most characters that an embed's description can have. */
const MaximumLength = 4096;

/** The most to show of each text when there is no difference to show, so that both fit. */
const MaximumExcerptLength = 2000;

/** How much of the unchanged text to show before the first change in an excerpt. */
const ExcerptContextLength = 200;

/**
 * Shows the difference between two texts, with the removed text struck through and the new text in bold. If comparing
 * them takes too long or the result does not fit in an embed's description, shows both texts from the first change on.
 */
export function getTextDifference(old: string, current: string): string {
	old = escapeMarkdown(old);
	current = escapeMarkdown(current);

	const changes: Change[] | undefined = diffWordsWithSpace(old, current, DiffOptions);
	const difference = changes
		?.map((result) => (result.added ? bold(result.value) : result.removed ? strikethrough(result.value) : result.value))
		.join(' ');
	if (difference && difference.length < MaximumLength) return difference;

	let start = 0;
	if (Math.max(old.length, current.length) > MaximumExcerptLength) {
		while (start < old.length && old[start] === current[start]) start++;
		start = Math.max(start - ExcerptContextLength, 0);
	}

	return `${strikethrough(getExcerpt(old, start))}\n${bold(getExcerpt(current, start))}`;
}

function getExcerpt(text: string, start: number): string {
	start = getBoundary(text, start);
	const prefix = start === 0 ? '' : '…';
	if (prefix.length + text.length - start <= MaximumExcerptLength) return prefix + text.slice(start);

	// The ellipsis at the end is part of the length
	const end = getBoundary(text, start + MaximumExcerptLength - prefix.length - 1);
	return `${prefix}${text.slice(start, end)}…`;
}

/** Moves a position back if it is in the middle of an emoji's surrogate pair or after a backslash that escapes. */
function getBoundary(text: string, position: number): number {
	const isInPair = /^[\uD800-\uDBFF][\uDC00-\uDFFF]$/.test(text.slice(Math.max(position - 1, 0), position + 1));
	if (isInPair) position--;

	let backslashes = 0;
	while (text[position - backslashes - 1] === '\\') backslashes++;
	return position - (backslashes % 2);
}
