import { getTextDifference as getDifference } from '#utils/text-difference';
import * as diff from 'diff';

vi.mock('diff', async (importOriginal) => {
	const original = await importOriginal<typeof diff>();
	return { ...original, diffWordsWithSpace: vi.fn(original.diffWordsWithSpace) };
});

const notice = 'There may be more.';
const getTextDifference = (old: string, current: string) => getDifference(old, current, notice);

describe('getTextDifference', () => {
	// The comparison stops after some time, which a busy machine could reach
	beforeEach(() => void vi.useFakeTimers());
	afterEach(() => void vi.useRealTimers());

	test('GIVEN a changed word THEN marks the old and the new one', () => {
		expect(getTextDifference('one two', 'one *three*')).toBe('one  ~~two~~ **\\*three\\***');
	});

	test('GIVEN a long text with a short change THEN returns the difference', () => {
		const text = 'a'.repeat(3990);
		expect(getTextDifference(`${text} old`, `${text} new`)).toBe(`${text}  ~~old~~ **new**`);
	});

	test('GIVEN many different emojis THEN fits in a description without cutting any', () => {
		const result = getTextDifference('😀'.repeat(1900), '😁'.repeat(1900));
		expect(result.length).toBeLessThan(4096);
		expect(result).toMatch(/^~~(?:😀)+…~~\n\*\*(?:😁)+…\*\*\nThere may be more\.$/u);
	});

	test('GIVEN a change after a long start that does not fit THEN shows the change', () => {
		const text = 'a '.repeat(1500);
		const result = getTextDifference(`${text}${'b'.repeat(900)}`, `${text}${'c'.repeat(900)}`);
		expect(result.length).toBeLessThan(4096);
		expect(result).toContain('bbb~~');
		expect(result).toContain('ccc**');
	});

	test('GIVEN changes at both ends of a long text THEN shows both', () => {
		const text = '*a* '.repeat(900);
		const result = getTextDifference(`one ${text}two`, `three ${text}four`);
		expect(result.length).toBeLessThan(4096);
		expect(result).toMatch(/^~~one~~ \*\*three\*\* .+….+ ~~two~~ \*\*four\*\*$/);
	});

	test('GIVEN changes that only fit without the text between them THEN shows every change', () => {
		const text = ' shared text shared text ';
		const result = getTextDifference(`${'a'.repeat(2028)}${text}x`, `${'b'.repeat(2028)}${text}y`);
		expect(result.length).toBeLessThan(4096);
		expect(result).toMatch(/^~~a+~~ \*\*b+\*\* … ~~x~~ \*\*y\*\*$/);
	});

	test('GIVEN texts that take too long to compare THEN shows both', () => {
		vi.mocked(diff.diffWordsWithSpace).mockReturnValueOnce(undefined!);
		expect(getTextDifference('one two', 'one three')).toBe('~~one two~~\n**one three**');
	});

	test('GIVEN a long text replaced by a short one THEN shows both whole', () => {
		const old = Array.from({ length: 3500 }, (_, index) => String.fromCharCode(0x4e00 + index)).join('');
		const current = Array.from({ length: 200 }, (_, index) => String.fromCharCode(0x6e00 + index)).join('');
		const result = getTextDifference(old, current);
		expect(result.length).toBeLessThan(4096);
		expect(result).toContain(old);
		expect(result).toContain(current);
	});

	test('GIVEN a whole text that ends with an ellipsis THEN does not add the notice', () => {
		const text = 'a'.repeat(1000);
		const result = getTextDifference(`${text}${'b'.repeat(1700)}…`, `${text}${'c'.repeat(1700)}…`);
		expect(result).toMatch(/^~~….+b…~~\n\*\*….+c…\*\*$/);
	});
});
