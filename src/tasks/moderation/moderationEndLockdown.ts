import { LanguageKeys } from '#lib/i18n/languageKeys';
import { fetchT } from '@sapphire/plugin-i18next';
import { LockdownNever, endLockdown, type LockdownData } from '#lib/moderation';
import { ResponseType, Task, type PartialResponseValue } from '#lib/schedule';
import { seconds } from '#utils/common';
import { getLogPrefix } from '#utils/functions';
import { isNullish } from '@sapphire/utilities';
import { DiscordAPIError, HTTPError, RESTJSONErrorCodes } from 'discord.js';

const DeletedErrors: unknown[] = [RESTJSONErrorCodes.UnknownChannel, RESTJSONErrorCodes.UnknownRole];

export class UserTask extends Task {
	public override async run(data: LockdownData & { id: number }): Promise<PartialResponseValue> {
		const guild = this.container.client.guilds.cache.get(data.guildId);
		if (isNullish(guild)) return { type: ResponseType.Ignore };
		if (!guild.available) return this.#retry();

		try {
			const t = await fetchT(guild);
			await endLockdown(guild, data.id, data, t(LanguageKeys.Commands.Lockdown.AuditLogExpired));
			// It is deleted by now, so there is nothing left to do with it:
			return { type: ResponseType.Ignore };
		} catch (error) {
			if (error instanceof HTTPError || (error as Error).name === 'AbortError') return this.#retry();
			if (error instanceof DiscordAPIError) {
				if (error.code === RESTJSONErrorCodes.UnknownGuild) return { type: ResponseType.Finished };
				// Something was deleted meanwhile, but the channels of a deleted category still have to be unlocked:
				if (DeletedErrors.includes(error.code)) return this.#retry();
			}

			this.container.logger.error(getLogPrefix(this), error);
			// Run it again on the next check. Rescheduling writes to the database, which may be what failed:
			if (!(error instanceof DiscordAPIError)) return { type: ResponseType.Ignore };

			// Keep the data, so that a moderator can still unlock it once the permissions are fixed:
			return { type: ResponseType.Update, value: LockdownNever };
		}
	}

	#retry() {
		return { type: ResponseType.Update, value: new Date(Date.now() + seconds(30)) } as const;
	}
}
