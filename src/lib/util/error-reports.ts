import type { ErrorEvent, EventHint, Exception } from '@sentry/node';
import { DiscordAPIError, HTTPError } from 'discord.js';

/** A URL can have the quotes that may also be around it, so {@link replaceUrls} leaves out the ones at its end. */
const UrlRegExp = /\bhttps?:\/\/[^\s"<>]+/gi;
const UrlEndCharacters = "'`.,:;!?()[]{}";
const DiscordApiUrl = 'https://discord.com/api/';
const TokenRegExp = /\/(webhooks|interactions)\/(\d+)\/[^\s'"`<>/?]+/g;

/** The calls at the end of a stack trace, which come after the error's message. */
const StackRegExp = /(?:\n {4}at [^\n"]*(?::\d+:\d+|<anonymous>|native|index \d+)\)?)+\s*$/;

/** A line in the message of an invalid request to Discord, e.g. `embeds[0].title[BASE_TYPE_REQUIRED]: This field is required`. */
const DiscordFieldRegExp = /^[\w.[\]]+\[\w+\]: /;

/** The start of a database error that Prisma has no message for. The code says what happened, and has no value in it. */
const DatabaseErrorRegExp =
	/^[^"]*?ConnectorError\(ConnectorError \{ user_facing_error: None, kind: QueryError\(PostgresError \{ code: "[\dA-Z]{5}", (?=message: ")/;

/** The code or the identifier of an error, e.g. `P2002` or `commands/moderation:roleNotAssignable`. */
const ErrorCodeRegExp = /^[\w:/.-]{1,100}$/;

/** Longer texts can take seconds to clean, and the bot waits meanwhile. */
const MaximumLength = 20_000;

/** The files of the bot and of Node.js. Sentry also reads lines of the message as calls, and those have other names. */
const FileNameRegExp = /^(?:app:\/\/\/(?!\.\.)|node:[\w/]+$)/;

/**
 * Removes the links, the tokens and the values that an error quotes, such as the ones Discord rejects. Keeps the IDs
 * and the Discord API routes, which are needed to find the cause of an error.
 * @param text The text to clean.
 */
export function cleanLogText(text: string): string {
	return cleanValues(cutText(text));
}

function cutText(text: string): string {
	if (text.length <= MaximumLength) return text;

	// The end of an ID or a value can be missing, and then the rest of it would not be recognized:
	const cut = text.slice(0, MaximumLength).replace(/\d{1,20}$/, '');
	const index = cut.search(/"|=\(|Failing row contains \(|Invalid regular expression: \//);
	return index === -1 ? cut : `${cut.slice(0, index)}<value>`;
}

function cleanValues(text: string): string {
	const stackIndex = text.search(StackRegExp);
	const message = stackIndex === -1 ? text : text.slice(0, stackIndex);
	const stack = stackIndex === -1 ? '' : text.slice(stackIndex);

	return cleanMessage(cleanLinks(message)) + cleanLinks(stack);
}

function cleanLinks(text: string): string {
	return replaceUrls(text, (url) => (url.startsWith(DiscordApiUrl) ? url.split('?', 1)[0] : '<url>')).replaceAll(TokenRegExp, '/$1/$2/<token>');
}

function replaceUrls(text: string, replacer: (url: string) => string): string {
	return text.replaceAll(UrlRegExp, (match) => {
		let end = match.length;
		while (UrlEndCharacters.includes(match[end - 1])) end--;

		// Without a quote, the rest is part of the URL or of the sentence, and it has no value in either case:
		const quote = match.slice(end).search(/['`]/);
		const length = quote === -1 ? match.length : end + quote;
		return replacer(match.slice(0, length)) + match.slice(length);
	});
}

function cleanMessage(text: string): string {
	const match = DatabaseErrorRegExp.exec(text)?.[0] ?? '';
	const start = match.includes('=(') ? '' : match;
	const cleaned = start + cleanQuotesAndDetails(text.slice(start.length));
	// The word filter of a server is a regular expression, and only the reason at the end does not come from it:
	return cleaned
		.replace(/Failing row contains \((?:[^]*\)|[^]*)/, 'Failing row contains (<value>)')
		.replace(/Invalid regular expression: \/(?:[^]*\/[a-z]*(?=: [\w ]+$)|[^]*)/, 'Invalid regular expression: <value>');
}

function cleanQuotesAndDetails(text: string): string {
	// PostgreSQL's details, e.g. `Key (id)=(1234)`:
	const start = text.indexOf('=(');
	const firstQuote = text.indexOf('"');
	const lastQuote = text.lastIndexOf('"');
	if (start === -1 || lastQuote < start) return cleanDetails(cleanQuotes(text));

	// Either can be part of the other's value, so remove everything from the first to the last of them:
	const end = text.lastIndexOf(')');
	const isCut = countQuotes(text) % 2 === 1 || (start < firstQuote && end < lastQuote);
	const rest = isCut ? '' : cleanDetails(text.slice(Math.max(end, lastQuote) + 1));
	return `${text.slice(0, Math.min(start, firstQuote))}<value>${rest}`;
}

function cleanDetails(text: string): string {
	// Without the closing parenthesis, the rest is part of the value:
	return text.replace(/=\((?:[^]*\)|[^]*)/, '=(<value>)');
}

function cleanQuotes(text: string): string {
	const first = text.indexOf('"');
	if (first === -1) return text;

	// Without the closing quote, everything after the first one could be part of the value:
	if (countQuotes(text) % 2 === 1) return `${text.slice(0, first)}<value>`;

	// Discord's errors have a line per field, so each can keep its name. Otherwise, a value can have several lines:
	const last = text.lastIndexOf('"');
	const lines = text.slice(text.lastIndexOf('\n', first) + 1, last + 1).split('\n');
	if (lines.length === 1 || lines.every((line) => DiscordFieldRegExp.test(line) && countQuotes(line) % 2 === 0)) {
		// A dot would also stop at other line separators, which can be part of the value:
		return text.replaceAll(/"[^\n]*"/g, '<value>');
	}

	return `${text.slice(0, first)}<value>${text.slice(last + 1)}`;
}

function countQuotes(text: string): number {
	return text.split('"').length - 1;
}

/**
 * Removes what could identify somebody from the text of an error.
 * @param text The text to clean.
 */
export function cleanErrorText(text: string): string {
	return cleanValues(replaceUrls(cutText(text), () => '<url>')).replaceAll(/\d{17,20}/g, '<id>');
}

/**
 * Turns an error into text for the logs. Printing the error itself would also print its properties, and some of them
 * hold the rejected value.
 * @param error The error to print.
 * @param seen The errors already printed, as an error can be its own cause.
 */
export function getErrorLogText(error: Error, seen = new Set<Error>()): string {
	seen.add(error);

	const text = error.stack || `${error.name}: ${error.message}`;
	const lines = [cleanLogText(text)];
	if (text.length > MaximumLength) lines.push(...getCutStack(text, error.message));
	if (error instanceof DiscordAPIError || error instanceof HTTPError) {
		lines.push(`Request: ${error.method} ${cleanLinks(error.url)} (${error.status})`);
	}

	// Prisma's and Node.js' errors have a code, and the ones for the user an identifier, which their stack may not have:
	for (const key of ['code', 'identifier']) {
		const value: unknown = Reflect.get(error, key);
		if (typeof value === 'string' && ErrorCodeRegExp.test(value)) lines.push(`${key}: ${value}`);
	}

	// Discord.js' builders have a list of errors as well, some with the name of the property before each:
	for (const inner of 'errors' in error && Array.isArray(error.errors) ? error.errors.flat() : []) {
		if (inner instanceof Error && !seen.has(inner)) lines.push(`Inner error: ${getErrorLogText(inner, seen)}`);
	}

	if (error.cause instanceof Error && !seen.has(error.cause)) lines.push(`Caused by: ${getErrorLogText(error.cause, seen)}`);
	return lines.join('\n');
}

/**
 * Gets the stack trace of an error whose message is so long that it was cut.
 */
function getCutStack(text: string, message: string): string[] {
	const index = text.indexOf(message);
	const stack = text.slice(index + message.length);
	// The message can change after the error is created, so make sure that there is nothing else in the rest:
	const isStack = index !== -1 && stack.length <= MaximumLength && stack.search(StackRegExp) === 0;
	return isStack ? [cleanLinks(stack.replace('\n', ''))] : [];
}

/**
 * Turns anything into text for the logs. Objects that are not errors only show their type, as any of their properties
 * can hold what somebody typed. The exception is a short `error`, which is how a failed sign-in with Discord says why.
 * @param value The value to print.
 */
export function getLogText(value: unknown): string {
	if (value instanceof Error) return getErrorLogText(value);
	if (typeof value === 'string') return cleanLogText(value);
	if (!isObject(value)) return String(value);

	// This does not read `constructor`, which can be one of those properties:
	const text = Object.prototype.toString.call(value);
	const error: unknown = Reflect.get(value, 'error');
	return typeof error === 'string' && ErrorCodeRegExp.test(error) ? `${text} (${error})` : text;
}

function isObject(value: unknown): value is object {
	return Object(value) === value;
}

/**
 * Makes a report with only the error, its stack trace and its tags, without anything that could identify somebody.
 * @param event The report about to be sent to Sentry.
 * @param hint Holds what was thrown, which can be something other than an error.
 * @returns The clean report, or `null` to not send it. This must never throw, as Sentry would then report that error
 * without cleaning it.
 */
export function cleanErrorReport(event: ErrorEvent, hint?: EventHint): ErrorEvent | null {
	try {
		// Sentry writes the contents of an array and the property names of other objects:
		const thrown = hint?.originalException;
		const thrownText = isObject(thrown) && !(thrown instanceof Error) ? getLogText(thrown) : null;

		return {
			type: event.type,
			event_id: event.event_id,
			timestamp: event.timestamp,
			platform: event.platform,
			level: event.level,
			release: event.release,
			dist: event.dist,
			environment: event.environment,
			sdk: event.sdk,
			modules: event.modules,
			debug_meta: event.debug_meta,
			// Only Sentry's client reads this one, and removes it before sending the report:
			sdkProcessingMetadata: event.sdkProcessingMetadata,
			contexts: cleanContexts(event.contexts),
			tags: event.tags,
			message: event.message && cleanErrorText(event.message),
			exception: event.exception && { values: event.exception.values?.map((exception) => cleanException(exception, thrownText)) }
		};
	} catch {
		return null;
	}
}

function cleanContexts(contexts: ErrorEvent['contexts']): ErrorEvent['contexts'] {
	return {
		trace: contexts?.trace && {
			trace_id: contexts.trace.trace_id,
			span_id: contexts.trace.span_id,
			parent_span_id: contexts.trace.parent_span_id
		},
		runtime: contexts?.runtime && { name: contexts.runtime.name, version: contexts.runtime.version }
	};
}

function cleanException({ type, value, mechanism, stacktrace }: Exception, thrownText: string | null): Exception {
	return {
		type,
		// Some errors have an object as their message:
		value: value && (thrownText ?? (typeof value === 'string' ? cleanErrorText(value) : '<value>')),
		mechanism: mechanism && {
			type: mechanism.type,
			handled: mechanism.handled,
			exception_id: mechanism.exception_id,
			parent_id: mechanism.parent_id,
			is_exception_group: mechanism.is_exception_group
		},
		stacktrace: stacktrace && {
			frames: stacktrace.frames?.filter((frame) => frame.lineno && FileNameRegExp.test(frame.filename ?? '')).map(({ vars, ...frame }) => frame)
		}
	};
}
