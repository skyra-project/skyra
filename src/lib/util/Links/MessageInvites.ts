import { cleanContent, findLinks } from '#utils/Links/MessageLinks';

/** What an invite cannot follow, as it would be part of another host: a letter or a number, but not one of an escape. */
const HostCharacter = String.raw`(?<!%[\da-f])[a-z\d]`;

/** The domains of the invites. Discord finds its own after a hyphen or an accent, where the others are another host. */
const Domains = String.raw`(?<!${HostCharacter})(discord\.gg|discord(?:app)?\.com|(?<!(?:${HostCharacter}|[\u00C0-\u024F])-*)(?:discord\.(?:io|me|plus|link)|invite\.(?:gg|ink)))`;

/** Discord also reads invites without a protocol. */
const InviteRegExp = new RegExp(String.raw`${Domains}(?::\d*)?(?=[/\\]([^\s<]*))`, 'gi');

/** An invite as it is written, where the code ends at the first character that it cannot have. */
const WrittenInviteRegExp = new RegExp(
	String.raw`${Domains}(?<!\.com(?!/invite/[\w-]{2}))(?=(?:/invite)?/([\w-]{2,})((?:%[\da-f]{2}|[\w-])*))`,
	'gi'
);

const InviteHostRegExp = /(?:^|\.)(discord\.(?:gg|io|me|plus|link)|invite\.(?:gg|ink)|discord(?:app)?\.com)$/;

const DotsRegExp = /(?:\.|%2e){2}/i;

/** The most parts to read of paths with dots, as each of those can give several invites. */
const MaximumSegments = 10_000;

const InviteDomainRegExp = /discord\.(?:gg|io|me|plus|link)|invite\.(?:gg|ink)|discord(?:app)?\.com/;

/** What an invite has at least, for the messages that have too much to read. A backslash can be an escape or a slash. */
const InviteEvidenceRegExp =
	/(?<![a-z\d-])(?:(?:discord\\*\.(?:gg|io|me|plus|link)|invite\\*\.(?:gg|ink))[.\\]*(?::\d*)?[/\\]|discord(?:app)?\\*\.com.*(?:[/\\]invite|invite[/\\]))/s;

export interface MessageInvite {
	readonly code: string;
	/** The link, to show in the logs. */
	readonly url: string;
	/** Whether the code is one of Discord's. The others are of sites that redirect to an invite. */
	readonly official: boolean;
}

/**
 * Finds the invites in a message, without repeats.
 * @param ignoredCodes The codes of the invites to leave out.
 * @returns The invites, or `null` if there is an invite but too much to read.
 */
export function findInvites(content: string, ignoredCodes: readonly string[]): MessageInvite[] | null {
	if (!readTexts(content.replaceAll('\\', '')).some((text) => InviteDomainRegExp.test(text))) return [];

	const links = findLinks(content);
	if (links === null && readTexts(content).some((text) => InviteEvidenceRegExp.test(text))) return null;

	let segments = 0;
	const invites = new Map<string, MessageInvite>();
	const add = (domain: string, names: readonly string[]) => {
		const invite = readInvite(domain, names);
		if (invite === null) return;

		// Markdown may also end the link before an underscore in the middle.
		const [code] = invite.code.split('_', 1);
		const shorter = invite.official && code.length >= 2 ? [createOfficialInvite(code)] : [];
		for (const entry of [invite, ...shorter]) {
			if (!entry.official || !ignoredCodes.includes(entry.code)) invites.set(entry.url, entry);
		}
	};

	const addPath = (host: string, path: string) => {
		const domain = InviteHostRegExp.exec(host)?.[1];
		if (domain === undefined || segments > MaximumSegments) return;

		const parts = path.split(/[?#]/, 1)[0].split(/[/\\]/);
		const hasDots = DotsRegExp.test(path);
		if (hasDots) segments += parts.length;
		for (const names of readPaths(parts, hasDots)) add(domain, names);
	};

	for (const match of cleanContent(content).matchAll(InviteRegExp)) addPath(match[1].toLowerCase(), `/${match[2]}`);
	for (const { destinations, path } of links ?? []) {
		for (const host of destinations) addPath(host, path);
	}

	for (const [, domain, code, rest] of content.matchAll(WrittenInviteRegExp)) {
		// The code may be the start of an ignored one.
		const whole = rest.length === 0 ? null : readInvite(domain.toLowerCase(), ['invite', decodeText(code + rest)]);
		if (whole?.official && ignoredCodes.includes(whole.code)) continue;

		add(domain.toLowerCase(), ['invite', code]);
	}

	return segments > MaximumSegments ? null : [...invites.values()];
}

/** Gets a message as it is written and with its escapes read, to look for the domain of an invite. */
function readTexts(content: string): string[] {
	const text = content.replace(/[\t\n\r\f]/g, '');
	const decoded = text.replace(/(?:%[\da-f]{2})+/gi, (bytes) => Buffer.from(bytes.replaceAll('%', ''), 'hex').toString());
	return [normalizeText(text), normalizeText(decoded)];
}

function decodeText(text: string): string {
	return text.replace(/%([0-7][\da-f])/gi, (_, code) => String.fromCharCode(parseInt(code, 16)));
}

function normalizeText(text: string): string {
	return text
		.normalize('NFKD')
		.replace(/\p{Default_Ignorable_Code_Point}/gu, '')
		.replaceAll('\u3002', '.')
		.toLowerCase();
}

/**
 * Resolves the dots of a path like a browser. The link may end before any of them, so it also gives the paths until each.
 * @returns The first two names of every path.
 */
function* readPaths(parts: readonly string[], hasDots: boolean): Generator<readonly string[]> {
	const parents: (readonly string[])[] = [];
	let names: readonly string[] = [];
	for (const part of parts.slice(1)) {
		if (!hasDots && names.length === 2) break;

		const text = decodeText(part);
		if (text === '.') continue;
		if (text === '..') {
			yield names;
			names = parents.pop() ?? [];
			continue;
		}

		parents.push(names);
		if (names.length < 2) names = [...names, ...text.split('/').filter((name) => name.length > 0)].slice(0, 2);
	}

	yield names;
}

function readInvite(domain: string, segments: readonly string[]): MessageInvite | null {
	const isLong = domain === 'discord.com' || domain === 'discordapp.com';
	const hasPrefix = segments[0]?.toLowerCase() === 'invite';
	if (isLong && !hasPrefix) return null;

	const segment = hasPrefix ? (segments[1] ?? (isLong ? undefined : 'invite')) : segments[0];
	const code = segment === undefined ? null : /^[\w-]{2,}/.exec(segment)?.[0];
	if (!code) return null;

	if (!isLong && domain !== 'discord.gg') return { code, url: `${domain}/${code}`, official: false };

	// Discord's codes have no underscores, so those at the end are of Markdown.
	const trimmed = code.replace(/(?<!_)_+$/, '');
	return trimmed.length < 2 ? null : createOfficialInvite(trimmed);
}

function createOfficialInvite(code: string): MessageInvite {
	return { code, url: `discord.gg/${code}`, official: true };
}
