import { TLDs } from '#lib/util/Links/TLDs';

/** The most pieces of text to read as hosts in a message. */
const MaximumReads = 2000;

/** The top-level domains, as the URL parser writes them. */
const KnownTLDs = new Set(TLDs.map((tld) => new URL(`http://${tld}`).hostname));

/** Discord's own domains, with at most one subdomain. */
const DiscordHostRegExp = /^(?:[^.]+\.)?(?:discord\.com|discordapp\.com|discordapp\.net|discord\.gg)$/;

/** Browsers read a backslash as a slash, and skip extra ones. */
const StartRegExp = /https?:[/\\]*|\/\/[/\\]*|www\./gi;

/** What can end a link: a quote, or what closes something in Discord's Markdown. */
const LinkEndRegExp = /["*`)\]>]|\|\||~~|_(?![0-9A-Za-z])/g;

/** What has to be before the link for each of them to close it. */
const MarkdownStarts = new Map([
	['*', /\*(?=\S)/],
	['_', /_/],
	['`', /`/],
	['||', /\|\|/],
	['~~', /~~/],
	[')', /\(/],
	[']', /\[/],
	['>', /</]
]);

/**
 * Markdown, a mention or an emoji that is closed for sure: plain text on one line, between spaces. Anything else may
 * still be open.
 */
const ClosedMarkdownRegExp =
	/(?<=^|\s)(?:\([\p{L}\p{M}\p{N} .,:!'&+-]+\)|((?:\*{1,3}(?!\*)|_{1,3}(?!_)|\|\|(?!\|)|~~(?!~)|`(?!`))+)[\p{L}\p{N}](?:[\p{L}\p{M}\p{N} .,:!'&+-]*[\p{L}\p{M}\p{N}.,:!])?([*_|~`]+)|<(?:@[!&]?|#|a?:\w+:)\d+>)(?=[\s.,:;!?]|$)/gu;

/** A backslash that Markdown removes from the target of a masked link. */
const MarkdownEscapeRegExp = /\\([^0-9A-Za-z\s])/g;

/** A link between angle brackets, which can have characters that end it elsewhere. */
const BracketLinkRegExp = /<(?=([\0-\x1F]*h[\t\n\r]*t[\t\n\r]*t[\t\n\r]*p[^ >]*))/gi; // eslint-disable-line no-control-regex

/** What is before a masked link's target, and the protocol of that target. */
const MaskedLinkRegExp = /\]\([\s<]*/g;
const MaskedProtocolRegExp = /[\0-\x1F]*https?\\?:/iy; // eslint-disable-line no-control-regex

/** What needs attention in the target of a masked link. */
const TargetStopRegExp = /[\s()\\]/g;

const NotHostRegExp = /[^0-9A-Za-z._%\-\x80-\uFFFF]/;
const SymbolRegExp = /(?=[^0-9A-Za-z._%\-\x80-\uFFFF])/;

/** The characters that make a link invalid when they are in its host. */
const ForbiddenRegExp = /[\0-\x20<>[\]^|\x7F]/; // eslint-disable-line no-control-regex

/** What can follow a host when a symbol comes before it. After any other symbol, the host goes on. */
const HostEndRegExp = /$|["'*`)\]>,;]|\|\||~~/y;

/** The text before the last underscore that can end a link. */
const ItalicEndRegExp = /^(.*)_(?![0-9A-Za-z])/s;

/** An allowed entry that is only a host. */
const HostEntryRegExp = /^(?:[^/\\?#@:]+|\[[^\]]*\])$/;

const NotLetterRegExp = /[^\p{ASCII}\p{Alphabetic}\p{N}\u3002\uFF0E\uFF61]/u;
const NotLatinRegExp = /[\u0250-\u1DFF\u1F00-\uFFFF]/;

export interface MessageLink {
	/**
	 * The hosts it may lead to, as the URL parser writes them. There are several when that depends on how much of the
	 * text Discord takes as the link.
	 */
	readonly hosts: readonly string[];
	/** The hosts that the path belongs to, which leaves out what is before an `@`. */
	readonly destinations: readonly string[];
	/** What follows the host. It may have text that is not part of the link. */
	readonly path: string;
	/** Whether it starts with `www.` instead of a protocol. */
	readonly isBare: boolean;
}

/**
 * Whether a message links to a host that is not allowed, or has too many links to read.
 */
export function hasBlockedLink(content: string, allowed: readonly string[]): boolean {
	const links = findLinks(content);
	if (links === null) return true;
	if (links.length === 0) return false;

	const allowedHosts = new Set(allowed.map((entry) => (HostEntryRegExp.test(entry) ? trimDots(parseHost(entry) ?? entry) : entry)));
	const isAllowed = (host: string) => DiscordHostRegExp.test(host) || allowedHosts.has(host);
	return links.some(({ hosts, isBare }) => !hosts.every((host) => isAllowed(host) || (isBare && isAllowed(host.replace(/^www\./, '')))));
}

/**
 * Finds the links in a message, without those inside the path of another.
 * @returns The links, or `null` if there are too many to read.
 */
export function findLinks(content: string): MessageLink[] | null {
	return new LinkReader(cleanContent(content)).run();
}

/**
 * Removes the characters that Markdown removes before it reads a text.
 */
export function cleanContent(content: string): string {
	return content.replaceAll('\f', '');
}

class LinkReader {
	private readonly links: MessageLink[] = [];
	private readonly parsed = new Map<string, string | null>();
	private readonly starts = new Map<string, number>();
	/** The content without the Markdown that is already closed, with the same length. */
	private readonly unclosed: string;
	private reads = 0;

	public constructor(private readonly content: string) {
		this.unclosed = content.replace(ClosedMarkdownRegExp, (text, open?: string, close?: string) =>
			open === [...(close ?? '')].reverse().join('') || open === undefined ? ' '.repeat(text.length) : text
		);
	}

	private get isFull() {
		return this.reads > MaximumReads;
	}

	public run(): MessageLink[] | null {
		for (const match of this.content.matchAll(/[^\s<]+/g)) {
			this.readWord(match[0], match.index);
		}

		for (const match of this.content.matchAll(BracketLinkRegExp)) {
			if (this.isFull) break;
			this.readTarget(match[1]);
		}

		for (const match of this.content.matchAll(MaskedLinkRegExp)) {
			if (this.isFull) break;

			const start = match.index + match[0].length;
			MaskedProtocolRegExp.lastIndex = start;
			if (!MaskedProtocolRegExp.test(this.content)) continue;

			// A target without an end takes the rest of the message, so many of them take long to read.
			const target = this.getMaskedTarget(start);
			this.reads += Math.floor(target.length / 100);
			this.readTarget(target.replace(MarkdownEscapeRegExp, '$1'));
		}

		return this.isFull ? null : this.links;
	}

	private readWord(word: string, offset: number) {
		let position = 0;
		while (!this.isFull) {
			StartRegExp.lastIndex = position;
			const match = StartRegExp.exec(word);
			if (match === null) return;

			const [start] = match;
			const end = match.index + start.length;
			const rest = word.slice(end);

			// The protocol may already be part of a text that was not a link.
			const slashes = match.index + Math.max(start.search(/[/\\]/), 0);
			const hasProtocol = /https?:$/i.test(word.slice(Math.max(slashes - 6, 0), slashes));
			const link = this.readLink(start, hasProtocol, rest);
			position = end + indexOrEnd(rest, NotHostRegExp);
			if (link === null) continue;
			this.links.push(link);

			// Another link may follow the host directly.
			const authority = rest.slice(0, rest.length - link.path.length);
			const host = authority.slice(authority.lastIndexOf('@') + 1);
			const text = host.replace(/:\d*$/, '');
			position = end + authority.length - host.length + indexOrEnd(host, NotHostRegExp);
			if (link.path.length === 0 || text.endsWith('_') || !this.parsed.get(link.isBare ? `www.${text}` : text)) continue;

			// Discord takes everything up to a space as the path, but only of links that start like this.
			position = end + authority.length + this.getPathLength(link.path, offset + match.index);
			if (start === 'http://' || start === 'https://') continue;
			position = Math.min(position, end + authority.length + indexOrEnd(link.path, /https?:/i));
		}
	}

	/** Gets where the path of a link ends, which is before the Markdown that was open when the link started. */
	private getPathLength(path: string, linkStart: number): number {
		for (const { 0: end, index } of path.matchAll(LinkEndRegExp)) {
			const pattern = MarkdownStarts.get(end);
			if (pattern === undefined) return index;

			let start = this.starts.get(end);
			if (start === undefined) {
				start = indexOrEnd(this.unclosed, pattern);
				this.starts.set(end, start);
			}
			if (start < linkStart) return index;
		}

		return path.length;
	}

	/** Reads the target of a link that Markdown marks. */
	private readTarget(target: string) {
		// Browsers remove these from any part of a link, and control characters from its start.
		const text = target.replace(/[\t\n\r]/g, '').replace(/^[\0-\x20]+/, ''); // eslint-disable-line no-control-regex
		const start = /^https?:[/\\]*/i.exec(text)?.[0];
		if (start === undefined) return;

		const link = this.readLink(start, true, text.slice(start.length));
		if (link !== null) this.links.push(link);
	}

	/** Gets the target of `[label](target)`. Parentheses inside it may have spaces. */
	private getMaskedTarget(start: number): string {
		const { content } = this;
		const lastClose = content.lastIndexOf(')');
		let position = start;
		while (position < content.length) {
			TargetStopRegExp.lastIndex = position;
			position = TargetStopRegExp.exec(content)?.index ?? content.length;

			const character = content[position];
			if (character === '\\') position += 2;
			else if (character === '(') position = position < lastClose ? content.indexOf(')', position) + 1 : position + 1;
			else break;
		}

		return content.slice(start, position);
	}

	private readLink(start: string, hasProtocol: boolean, rest: string): MessageLink | null {
		const authority = rest.slice(0, indexOrEnd(rest, /[/\\?#]/));
		const path = rest.slice(authority.length);
		const isBare = start.endsWith('.');

		const users = new Set<string>();
		const destinations = new Set<string>();
		if (isBare) {
			const text = authority.slice(0, indexOrEnd(authority, NotHostRegExp));
			this.readHosts(`www.${text}`, false, destinations);

			// A word can end in "www", so one label after it is not enough.
			for (const host of destinations) {
				if (host.split('.').length < 3) destinations.delete(host);
			}
		} else {
			// What is before an `@` is a user name, unless the link ends before it.
			const parts = authority.split('@');
			const destination = parts.pop()!;
			for (const part of parts) this.readAuthorityPart(part, hasProtocol, users);
			this.readAuthorityPart(destination, hasProtocol, destinations);
		}

		const hosts = [...new Set([...users, ...destinations])];
		return hosts.length === 0 ? null : { hosts, destinations: [...destinations], path, isBare };
	}

	private readAuthorityPart(part: string, hasProtocol: boolean, hosts: Set<string>) {
		const address = /^\[[^\]]*\]/.exec(part)?.[0];
		if (address !== undefined) {
			this.readHost(address, true, hosts);
			return;
		}

		// What follows a colon is a port or a password.
		const [text] = part.split(':', 1);
		const end = indexOrEnd(text, NotHostRegExp);
		this.readHosts(text.slice(0, end), hasProtocol, hosts);
		if (!hasProtocol) return;

		// Browsers accept other symbols in a subdomain, so the text after one may be the end of a longer host.
		const others = text.slice(end, indexOrEnd(text, ForbiddenRegExp)).split(SymbolRegExp);
		let position = end;
		for (const other of others) {
			position += other.length;
			HostEndRegExp.lastIndex = position;
			// Otherwise, only an underscore can end the link before
			const piece = HostEndRegExp.test(text) ? other : (ItalicEndRegExp.exec(other)?.[1] ?? '');
			if (piece.length > 1) this.readHosts(piece, false, hosts);
		}
	}

	/** Reads the host of a text, and the ones before an underscore that can end a link in Markdown. */
	private readHosts(text: string, isNumberAllowed: boolean, hosts: Set<string>) {
		if (text.length === 0) return;

		this.reads++;
		const ends = [text.length, text.indexOf('__'), text.search(/_[^_0-9A-Za-z]/)];
		for (const end of ends) {
			if (end === -1) continue;

			// Other text may follow the host without a space, and Latin letters are part of the same word.
			const whole = text.slice(0, end);
			const letters = whole.slice(0, indexOrEnd(whole, NotLetterRegExp));
			const latin = whole.slice(0, indexOrEnd(whole, NotLatinRegExp));
			[whole, letters, latin].some((text) => this.readHost(text, isNumberAllowed, hosts));
		}
	}

	/** Adds the host of a text as a browser reads it, if it can exist. */
	private readHost(text: string, isNumberAllowed: boolean, hosts: Set<string>): boolean {
		let host = this.parsed.get(text);
		if (host === undefined) {
			host = readHostname(text);
			this.parsed.set(text, host);
		}

		// Any number is an address, so `//2` is only one with a protocol.
		if (host === null || (!isNumberAllowed && /^[\d.]+$/.test(host) && !text.startsWith(host))) return false;

		hosts.add(host);
		return true;
	}
}

function readHostname(text: string): string | null {
	// Without the symbols, an accent that follows has nothing to be on.
	const parsed = parseHost(text.replace(/^[._-]+|(?<![._-])[._-]+$/g, '')) ?? parseHost(text);
	if (parsed === null) return null;

	const host = trimDots(parsed);
	if (host === 'localhost' || host.startsWith('[') || /^\d+(?:\.\d+){3}$/.test(host)) return host;

	const labels = host.split('.');
	if (labels.length < 2 || !KnownTLDs.has(labels.at(-1)!) || labels.some((label) => label.length === 0)) return null;

	// Only subdomains can have symbols.
	return /^[\w-]+$/.test(labels.at(-2)!) ? host : null;
}

function parseHost(text: string): string | null {
	return text.length === 0 ? null : (URL.parse(`http://${text}/`)?.hostname ?? null);
}

function trimDots(text: string): string {
	return text.replace(/^\.+|(?<!\.)\.+$/g, '');
}

function indexOrEnd(text: string, pattern: RegExp): number {
	const index = text.search(pattern);
	return index === -1 ? text.length : index;
}
