import '#lib/setup';

import { SkyraClient } from '#lib/SkyraClient';
import { rootFolder } from '#utils/constants';
import { cleanErrorReport } from '#utils/error-reports';
import { container } from '@sapphire/framework';
import * as Sentry from '@sentry/node';
import { envIsDefined, envParseString } from '@skyra/env-utilities';

const client = new SkyraClient();

// Load in Sentry for error logging
if (envIsDefined('SENTRY_URL')) {
	Sentry.init({
		dsn: envParseString('SENTRY_URL'),
		beforeSend: cleanErrorReport,
		// Sentry would cut the text before it is cleaned, which can remove the end of a value:
		maxValueLength: 0,
		maxBreadcrumbs: 0,
		integrations: (integrations) => [
			// These two are added by default, and print the errors with the values that the logger removes:
			...integrations.filter(({ name }) => name !== 'OnUncaughtException' && name !== 'OnUnhandledRejection'),
			Sentry.consoleIntegration(),
			Sentry.functionToStringIntegration(),
			Sentry.linkedErrorsIntegration(),
			Sentry.httpIntegration({ breadcrumbs: true }),
			Sentry.prismaIntegration(),
			Sentry.rewriteFramesIntegration({ root: rootFolder })
		]
	});
}

// Sentry does nothing without its URL. It can throw while it reads an error, which would hide that error and stop the bot:
const capture = (...args: Parameters<typeof Sentry.captureException>) => {
	try {
		Sentry.captureException(...args);
	} catch (error) {
		container.logger.error('Could not send an error to Sentry:', error);
	}
};

process.on('uncaughtException', (error) => {
	container.logger.fatal('Uncaught exception:', error);
	capture(error, { captureContext: { level: 'fatal' }, mechanism: { handled: false, type: 'onuncaughtexception' } });
	void Sentry.close(2000).finally(() => process.exit(1));
});

process.on('unhandledRejection', (error) => {
	container.logger.fatal('Unhandled rejection:', error);
	capture(error, { mechanism: { handled: false, type: 'onunhandledrejection' } });
});

try {
	// Login to the Discord gateway
	await client.login();
} catch (error) {
	container.logger.error(error);
	await client.destroy();
	process.exit(1);
}
