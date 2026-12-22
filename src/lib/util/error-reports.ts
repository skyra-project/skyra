import type { ErrorEvent } from '@sentry/node';

/**
 * Removes what could identify somebody from the text of an error. Discord, for example, quotes the values it rejects.
 * @param text The text to clean.
 */
export function cleanErrorText(text: string): string {
	return (
		text
			.replaceAll(/\bhttps?:\/\/[^\s'"`<>]+/g, '<url>')
			// Values in the same line first, so that Discord's errors keep the name of every field:
			.replaceAll(/".*"/g, '<value>')
			.replaceAll(/"[^]*"/g, '<value>')
			// PostgreSQL's details, e.g. `Key (id)=(1234)`:
			.replaceAll(/=\([^)]*\)/g, '=(<value>)')
			.replaceAll(/\d{17,20}/g, '<id>')
	);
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
