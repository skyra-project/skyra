import { LanguageKeys } from '#lib/i18n/languageKeys';
import { ModerationActions, ModerationTask, type ModerationData } from '#lib/moderation';
import { UserError } from '@sapphire/framework';
import { fetchT } from '@sapphire/plugin-i18next';
import { DiscordAPIError, RESTJSONErrorCodes, type Guild } from 'discord.js';

export class UserModerationTask extends ModerationTask {
	protected async handle(guild: Guild, data: ModerationData) {
		const t = await fetchT(guild);
		const reason = `[MODERATION] Mute released after ${t(LanguageKeys.Globals.DurationValue, { value: data.duration })}`;
		const actionData = await this.getActionData(guild, data);
		await ModerationActions.mute.undo(guild, { user: data.userID, reason }, actionData);
		return null;
	}

	protected override isTargetGone(error: unknown) {
		// Even if the role was deleted, the roles that were taken from the user have not been given back:
		if (error instanceof UserError && error.identifier === LanguageKeys.Commands.Moderation.ActionRoleNotConfigured) return false;
		// The same if one of them was deleted while they were given back, and trying again leaves it out:
		if (error instanceof DiscordAPIError && error.code === RESTJSONErrorCodes.UnknownRole) return false;
		return super.isTargetGone(error);
	}
}
