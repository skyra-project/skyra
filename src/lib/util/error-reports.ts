import type { ErrorEvent } from '@sentry/node';
import { DiscordAPIError, HTTPError } from 'discord.js';

const UrlRegExp = /\bhttps?:\/\/[^\s'"`<>]+/g;
const DiscordApiUrl = 'https://discord.com/api/';
const TokenRegExp = /\/(webhooks|interactions)\/(\d+)\/[^\s'"`<>/?]+/g;

/** The calls at the end of a stack trace, which come after the error's message. */
const StackRegExp = /(?:\n {4}at [^\n"]*(?::\d+:\d+|<anonymous>|native|index \d+)\)?)+\s*$/;

/** A line in the message of an invalid request to Discord, e.g. `embeds[0].title[BASE_TYPE_REQUIRED]: This field is required`. */
const DiscordFieldRegExp = /^[\w.[\]]+\[\w+\]: /;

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
	text = text.slice(0, MaximumLength);
	const stackIndex = text.search(StackRegExp);
	const message = stackIndex === -1 ? text : text.slice(0, stackIndex);
	const stack = stackIndex === -1 ? '' : text.slice(stackIndex);

	return (
		cleanQuotes(cleanLinks(message))
			// PostgreSQL's details, e.g. `Key (id)=(1234)`:
			.replace(/=\([^]*\)/, '=(<value>)') + cleanLinks(stack)
	);
}

function cleanLinks(text: string): string {
	return text
		.replaceAll(UrlRegExp, (url) => (url.startsWith(DiscordApiUrl) ? url.split('?', 1)[0] : '<url>'))
		.replaceAll(TokenRegExp, '/$1/$2/<token>');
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
		return text.replaceAll(/".*"/g, '<value>');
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
	return cleanLogText(text.slice(0, MaximumLength).replaceAll(UrlRegExp, '<url>')).replaceAll(/\d{17,20}/g, '<id>');
}

/**
 * Turns an error into text for the logs. Printing the error itself would also print its properties, and some of them
 * hold the rejected value.
 * @param error The error to print.
 * @param seen The errors already printed, as an error can be its own cause.
 */
export function getErrorLogText(error: Error, seen = new Set<Error>()): string {
	seen.add(error);

	const lines = [cleanLogText(error.stack || `${error.name}: ${error.message}`)];
	if (error instanceof DiscordAPIError || error instanceof HTTPError) {
		lines.push(`Request: ${error.method} ${cleanLinks(error.url)} (${error.status})`);
	}

	for (const inner of error instanceof AggregateError ? error.errors : []) {
		if (inner instanceof Error && !seen.has(inner)) lines.push(`Inner error: ${getErrorLogText(inner, seen)}`);
	}

	if (error.cause instanceof Error && !seen.has(error.cause)) lines.push(`Caused by: ${getErrorLogText(error.cause, seen)}`);
	return lines.join('\n');
}

/**
 * Leaves only the error, its stack trace and its tags in a report, without anything that could identify somebody.
 * @param event The report about to be sent to Sentry.
 * @returns The clean report, or `null` to not send it. This must never throw, as Sentry would then report that error
 * without cleaning it.
 */
export function cleanErrorReport(event: ErrorEvent): ErrorEvent | null {
	try {
		delete event.breadcrumbs;
		delete event.extra;
		delete event.request;
		delete event.server_name;
		delete event.transaction;
		delete event.user;

		if (event.message) event.message = cleanErrorText(event.message);
		for (const exception of event.exception?.values ?? []) {
			// Some errors have an object as their message:
			if (exception.value) exception.value = typeof exception.value === 'string' ? cleanErrorText(exception.value) : '<value>';
			if (exception.stacktrace?.frames) {
				exception.stacktrace.frames = exception.stacktrace.frames.filter(
					(frame) => frame.lineno && FileNameRegExp.test(frame.filename ?? '')
				);
			}
		}

		return event;
	} catch {
		return null;
	}
}
