import { LanguageKeys } from '#lib/i18n/languageKeys';
import { translate } from '#lib/i18n/translate';
import type { ModerationManager } from '#lib/moderation';
import { getModeration } from '#utils/functions';
import { Resolvers, Result, UserError, err, ok } from '@sapphire/framework';
import type { TFunction } from '@sapphire/plugin-i18next';
import type { Guild } from 'discord.js';

export async function resolveCaseId(parameter: string, t: TFunction, guild: Guild): Promise<Result<number, UserError>> {
	const moderation = getModeration(guild);
	const maximum = await moderation.getCurrentId();
	// The entries imported in September 2018 start at 0, so 0 is also the latest ID in servers with a single one:
	if (maximum === 0 && (await moderation.fetch(0)) === null) {
		return err(new UserError({ identifier: LanguageKeys.Arguments.CaseNoEntries, context: { parameter } }));
	}

	if (t(LanguageKeys.Arguments.CaseLatestOptions).includes(parameter)) return ok(maximum);
	return Resolvers.resolveInteger(parameter, { minimum: 0, maximum }) //
		.mapErr((error) => new UserError({ identifier: translate(error), context: { parameter, minimum: 0, maximum } }));
}

export async function resolveCase(parameter: string, t: TFunction, guild: Guild): Promise<Result<ModerationManager.Entry, UserError>> {
	const result = await resolveCaseId(parameter, t, guild);
	return result.match({
		ok: async (value) => {
			const entry = await getModeration(guild).fetch(value);
			return entry ? ok(entry) : err(new UserError({ identifier: LanguageKeys.Arguments.CaseUnknownEntry, context: { parameter } }));
		},
		err: (error) => err(error)
	});
}
