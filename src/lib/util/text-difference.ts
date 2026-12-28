import { escapeMarkdown } from '#utils/External/escapeMarkdown';
import { bold, strikethrough } from '@discordjs/builders';
import { diffWordsWithSpace, type Change } from 'diff';

/** The library returns `undefined` after `timeout` milliseconds, which its types do not have. */
const DiffOptions = { ignoreCase: false, timeout: 15 };

/** The most characters that an embed's description can have. */
const MaximumLength = 4096;

/** How much of the unchanged text to show next to each change, from the most to the least, when all of it does not fit. */
const ContextLengths = [200, 50, 10, 0];

/** The most to show of both texts together when they do not fit whole, which leaves room for the notice. */
const MaximumExcerptsLength = 3900;

/** How much of the unchanged text to show before the first change in an excerpt. */
const ExcerptContextLength = 200;

/**
 * Shows the difference between two texts, with the removed text struck through and the new text in bold. The unchanged
 * text is shortened if the result does not fit in an embed's description. If comparing them takes too long or the changes
 * do not fit either, shows both texts, from the first change on if they are too long.
 * @param notice What to add when a text is cut at its end, as there may be more changes.
 */
export function getTextDifference(old: string, current: string, notice: string): string {
	old = escapeMarkdown(old);
	current = escapeMarkdown(current);

	const changes: Change[] | undefined = diffWordsWithSpace(old, current, DiffOptions);
	if (changes) {
		for (const context of [Infinity, ...ContextLengths]) {
			const difference = formatChanges(changes, context);
			if (difference.length < MaximumLength) return difference;
		}
	}

	const texts = `${strikethrough(old)}\n${bold(current)}`;
	if (texts.length < MaximumLength) return texts;

	let start = 0;
	while (start < old.length && old[start] === current[start]) start++;
	start = Math.max(start - ExcerptContextLength, 0);

	// A short text leaves its room to the other one
	const half = MaximumExcerptsLength / 2;
	const excerpts = [
		getExcerpt(old, start, Math.max(MaximumExcerptsLength - (current.length - start), half)),
		getExcerpt(current, start, Math.max(MaximumExcerptsLength - (old.length - start), half))
	];
	const lines: string[] = [strikethrough(excerpts[0].text), bold(excerpts[1].text)];
	if (excerpts.some((excerpt) => excerpt.isCut)) lines.push(notice);
	return lines.join('\n');
}

function formatChanges(changes: readonly Change[], context: number): string {
	return changes
		.map(({ added, removed, value }, index) => {
			if (added) return bold(value);
			if (removed) return strikethrough(value);

			// Before the first change and after the last one, only one side is next to a change
			const before = index === 0 ? 0 : context;
			const after = index > 0 && index === changes.length - 1 ? 0 : context;
			if (value.length <= before + after + 1) return value;
			return `${value.slice(0, getBoundary(value, before))}…${value.slice(getBoundary(value, value.length - after))}`;
		})
		.join(' ');
}

function getExcerpt(text: string, start: number, maximum: number) {
	start = getBoundary(text, start);
	const prefix = start === 0 ? '' : '…';
	if (prefix.length + text.length - start <= maximum) return { text: prefix + text.slice(start), isCut: false };

	// The ellipsis at the end is part of the length
	const end = getBoundary(text, start + maximum - prefix.length - 1);
	return { text: `${prefix}${text.slice(start, end)}…`, isCut: true };
}

/** Moves a position back if it is in the middle of an emoji's surrogate pair or after a backslash that escapes. */
function getBoundary(text: string, position: number): number {
	const isInPair = /^[\uD800-\uDBFF][\uDC00-\uDFFF]$/.test(text.slice(Math.max(position - 1, 0), position + 1));
	if (isInPair) position--;

	let backslashes = 0;
	while (text[position - backslashes - 1] === '\\') backslashes++;
	return position - (backslashes % 2);
}
