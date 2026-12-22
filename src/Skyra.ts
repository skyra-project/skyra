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
		integrations: [
			Sentry.consoleIntegration(),
			Sentry.functionToStringIntegration(),
			Sentry.linkedErrorsIntegration(),
			// Sentry would print these errors itself, with the values that the logger removes:
			Sentry.onUncaughtExceptionIntegration({
				onFatalError(error) {
					container.logger.fatal('Uncaught exception:', error);
					void Sentry.close(2000).finally(() => process.exit(1));
				}
			}),
			Sentry.onUnhandledRejectionIntegration({ mode: 'none' }),
			Sentry.httpIntegration({ breadcrumbs: true }),
			Sentry.prismaIntegration(),
			Sentry.rewriteFramesIntegration({ root: rootFolder })
		]
	});

	process.on('unhandledRejection', (error) => container.logger.fatal('Unhandled rejection:', error));
}

try {
	// Login to the Discord gateway
	await client.login();
} catch (error) {
	container.logger.error(error);
	await client.destroy();
	process.exit(1);
}
