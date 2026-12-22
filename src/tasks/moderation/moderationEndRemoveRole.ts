import { LanguageKeys } from '#lib/i18n/languageKeys';
import { ModerationActions, ModerationTask, type ModerationData } from '#lib/moderation';
import { fetchT } from '@sapphire/plugin-i18next';
import { isNullish } from '@sapphire/utilities';
import type { Guild, Snowflake } from 'discord.js';

export class UserModerationTask extends ModerationTask {
	protected async handle(guild: Guild, data: ModerationData<{ role: Snowflake }>) {
		// If the role was deleted, there is nothing to undo:
		const role = guild.roles.cache.get(data.extraData.role);
		if (isNullish(role)) return null;

		const t = await fetchT(guild);
		const reason = `[MODERATION] Role re-added after ${t(LanguageKeys.Globals.DurationValue, { value: data.duration })}`;
		const actionData = await this.getActionData(guild, data.userID, role);
		await ModerationActions.roleRemove.undo(guild, { user: data.userID, reason }, actionData);
		return null;
	}
}
