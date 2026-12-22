import { cleanContent, findLinks } from '#utils/Links/MessageLinks';

/** The most invites of Discord to look up in a message. */
const MaximumInvites = 50;

/** Discord also reads invites without a protocol. */
const InviteRegExp = /(discord\.(?:gg|io|me|plus|link)|invite\.(?:gg|ink)|discord(?:app)?\.com)(?::\d*)?(?=[/\\]([^\s<]*))/gi;

const InviteHostRegExp = /(?:^|\.)(discord\.(?:gg|io|me|plus|link)|invite\.(?:gg|ink)|discord(?:app)?\.com)$/;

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
 * @returns The invites, or `null` if there are too many to read.
 */
export function findInvites(content: string, ignoredCodes: readonly string[]): MessageInvite[] | null {
	const links = findLinks(content);
	if (links === null) return null;

	const invites = new Map<string, MessageInvite>();
	const add = (host: string, path: string) => {
		const invite = readInvite(host, path);
		if (invite === null) return;

		// Markdown may end the link before an underscore, and Discord's codes have none.
		const [code] = invite.code.split('_', 1);
		const shorter = invite.official && code.length >= 2 ? [createOfficialInvite(code)] : [];
		for (const entry of [invite, ...shorter]) {
			if (!entry.official || !ignoredCodes.includes(entry.code)) invites.set(entry.url, entry);
		}
	};

	for (const match of cleanContent(content).matchAll(InviteRegExp)) add(match[1].toLowerCase(), `/${match[2]}`);
	for (const { hosts, path } of links) {
		for (const host of hosts) add(host, path);
	}

	const values = [...invites.values()];
	return values.filter((invite) => invite.official).length > MaximumInvites ? null : values;
}

function readInvite(host: string, path: string): MessageInvite | null {
	const domain = InviteHostRegExp.exec(host)?.[1];
	if (domain === undefined) return null;

	// The parser resolves backslashes and dots like a browser.
	const { pathname } = new URL(`https://discord.gg${path}`);
	const segments = pathname
		.replace(/%([0-7][\da-f])/gi, (_, code) => String.fromCharCode(parseInt(code, 16)))
		.split('/')
		.filter((segment) => segment.length > 0);

	const isLong = domain === 'discord.com' || domain === 'discordapp.com';
	const hasPrefix = segments[0]?.toLowerCase() === 'invite';
	if (isLong && !hasPrefix) return null;

	const segment = hasPrefix ? (segments[1] ?? (isLong ? undefined : 'invite')) : segments[0];
	const code = segment === undefined ? null : /^[\w-]{2,}/.exec(segment)?.[0];
	if (!code) return null;

	const official = isLong || domain === 'discord.gg';
	return official ? createOfficialInvite(code) : { code, url: `${domain}/${code}`, official };
}

function createOfficialInvite(code: string): MessageInvite {
	return { code, url: `discord.gg/${code}`, official: true };
}
