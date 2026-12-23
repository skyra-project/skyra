import { findInvites } from '#utils/Links/MessageInvites';
import { hasBlockedLink } from '#utils/Links/MessageLinks';

describe('MessageLinks', () => {
	const allowed = ['allowed.com', 'bücher.example.com'];

	test.each([
		'no link',
		'// a comment',
		'https://file.notatld',
		'https://allowed.com/path?a=b',
		'https://allowed.com/web/*/https://example.com',
		'**docs** https://allowed.com/web/*/https://example.com',
		'https://allowed.com/~user?u=https://example.com',
		'See https://allowed.com.',
		'**www.allowed.com**',
		'[a](https://allowed.com)',
		'https://user:pass@allowed.com:443/',
		'https://bücher.example.com',
		'https://cdn.discordapp.com/x.png',
		'https://media.discordapp.net/x.png',
		'awww.so cute',
		'//console.log(user.name)',
		'`https://{window.location.host}/ws`',
		'{"url":"https://allowed.com","name":"file.py"}',
		'[a](https://allowed.com)[b.py](https://allowed.com)'
	])('GIVEN %j THEN returns false', (content) => {
		expect(hasBlockedLink(content, allowed)).toBe(false);
	});

	test.each([
		'https://example.com',
		'<https://example.com>',
		'[a](https://example.com)',
		'//example.com',
		'www.example.com',
		'https://www.allowed.com',
		'https://allowed.com https://example.com',
		'**docs https://allowed.com/**https://example.com',
		'https://127.0.0.1:80',
		'http://localhost'
	])('GIVEN %j THEN returns true', (content) => {
		expect(hasBlockedLink(content, allowed)).toBe(true);
	});

	test('GIVEN too many links THEN returns true', () => {
		expect(hasBlockedLink('//a.b '.repeat(3000), allowed)).toBe(true);
	});
});

describe('MessageInvites', () => {
	const find = (content: string) => findInvites(content, ['skyra'])?.map((invite) => invite.url);

	test.each([
		['discord.gg/code', ['discord.gg/code']],
		['https://discord.com/invite/code?a=b', ['discord.gg/code']],
		['discord.gg/one Discord.com/invite/one discord.gg/two', ['discord.gg/one', 'discord.gg/two']],
		['discord.gg/skyra discord.me/skyra', ['discord.me/skyra']],
		['__discord.gg/one__ __discord.gg/two__', ['discord.gg/one', 'discord.gg/two']],
		['https://discord.me@example.com/docs', []],
		['https://notdiscord.me:443/docs', []],
		['discord.gg/sky%72a', []],
		['https://discord.com/channels/1/2', []],
		['https://discord.gg', []]
	])('GIVEN %j THEN returns %j', (content, expected) => {
		expect(find(content)).toEqual(expected);
	});

	test('GIVEN too many links without an invite THEN returns an empty array', () => {
		expect(findInvites('//a.b '.repeat(3000), [])).toEqual([]);
		expect(findInvites(`https://discord.com/channels/1/2 ${'//a.b '.repeat(3000)}`, [])).toEqual([]);
	});

	test('GIVEN too many links with an invite THEN returns null', () => {
		expect(findInvites(`discord.gg/code ${'//a.b '.repeat(3000)}`, [])).toBeNull();
	});

	test('GIVEN many invites THEN returns them all', () => {
		expect(findInvites(Array.from({ length: 50 }, (_, index) => `discord.gg/code${index}`).join(' '), [])).toHaveLength(50);
	});
});
