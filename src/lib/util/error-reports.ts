import type { ErrorEvent } from '@sentry/node';

const UrlRegExp = /\bhttps?:\/\/[^\s'"`<>]+/g;
const DiscordApiUrl = 'https://discord.com/api/';

/**
 * Removes the links and the values that an error quotes, such as the ones Discord rejects. Keeps the IDs and the
 * Discord API routes, which are needed to find the cause of an error.
 * @param text The text to clean.
 */
export function cleanLogText(text: string): string {
	return (
		text
			.replaceAll(UrlRegExp, (url) => (url.startsWith(DiscordApiUrl) ? url.split('?', 1)[0] : '<url>'))
			// Values in the same line first, so that Discord's errors keep the name of every field:
			.replaceAll(/".*"/g, '<value>')
			.replaceAll(/"[^]*"/g, '<value>')
			// PostgreSQL's details, e.g. `Key (id)=(1234)`:
			.replaceAll(/=\([^)]*\)/g, '=(<value>)')
	);
}

/**
 * Removes what could identify somebody from the text of an error.
 * @param text The text to clean.
 */
export function cleanErrorText(text: string): string {
	return cleanLogText(text)
		.replaceAll(UrlRegExp, '<url>')
		.replaceAll(/\d{17,20}/g, '<id>');
}

/**
 * Turns an error into text for the logs. Printing the error itself would also print its properties, and some of them
 * hold the rejected value.
 * @param error The error to print.
 */
export function getErrorLogText(error: Error): string {
	const text = cleanLogText(error.stack || `${error.name}: ${error.message}`);
	return error.cause instanceof Error ? `${text}\nCaused by: ${getErrorLogText(error.cause)}` : text;
}

/**
 * Leaves only the error, its stack trace and its tags in a report, without anything that could identify somebody.
 * @param event The report about to be sent to Sentry.
 */
export function cleanErrorReport(event: ErrorEvent): ErrorEvent {
	delete event.breadcrumbs;
	delete event.extra;
	delete event.request;
	delete event.server_name;
	delete event.user;

	if (event.message) event.message = cleanErrorText(event.message);
	for (const exception of event.exception?.values ?? []) {
		if (exception.value) exception.value = cleanErrorText(exception.value);
	}

	return event;
}
