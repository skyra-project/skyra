import { readSettings } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { ModerationCommand } from '#lib/moderation';
import { getModeration } from '#utils/functions';
import { TypeVariation, type Unlock } from '#utils/moderationConstants';
import { ApplyOptions } from '@sapphire/decorators';
import { PermissionFlagsBits } from 'discord.js';

type Type = TypeVariation.Ban;
type ValueType = Unlock | null;

@ApplyOptions<ModerationCommand.Options<Type>>({
	aliases: ['ub'],
	chatInput: { key: LanguageKeys.Commands.Moderation.ChatInputUnban, defaultMemberPermissions: PermissionFlagsBits.BanMembers },
	description: LanguageKeys.Commands.Moderation.UnbanDescription,
	detailedDescription: LanguageKeys.Commands.Moderation.UnbanExtended,
	requiredClientPermissions: [PermissionFlagsBits.BanMembers],
	requiredMember: false,
	type: TypeVariation.Ban,
	isUndoAction: true
})
export class UserModerationCommand extends ModerationCommand<Type, ValueType> {
	public override async preHandle(source: ModerationCommand.Source) {
		const settings = await readSettings(source.guild);
		return settings.eventsBanRemove ? { unlock: getModeration(source.guild).createLock() } : null;
	}

	public override postHandle(_source: ModerationCommand.Source, { preHandled }: ModerationCommand.PostHandleParameters<ValueType>) {
		preHandled?.unlock();
	}
}
