import { CLIENT_OPTIONS } from '#root/config';
import { cleanLogText, getErrorLogText } from '#utils/error-reports';
import { LogLevel } from '@sapphire/framework';
import { Logger } from '@sapphire/plugin-logger';

/** Keeps links and rejected values out of the warnings and errors written to the server logs. */
class SafeLogger extends Logger {
	public override write(level: LogLevel, ...values: readonly unknown[]) {
		super.write(level, ...(level >= LogLevel.Warn ? values.map((value) => this.clean(value)) : values));
	}

	private clean(value: unknown) {
		try {
			if (value instanceof Error) return getErrorLogText(value);
			return typeof value === 'string' ? cleanLogText(value) : value;
		} catch {
			return '<error could not be printed>';
		}
	}
}

CLIENT_OPTIONS.logger!.instance = new SafeLogger(CLIENT_OPTIONS.logger);
