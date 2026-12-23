import { readSettings } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { ModerationCommand } from '#lib/moderation';
import { getModeration } from '#utils/functions';
import { TypeVariation, type Unlock } from '#utils/moderationConstants';
import { ApplyOptions } from '@sapphire/decorators';
import { PermissionFlagsBits } from 'discord.js';

type Type = TypeVariation.Kick;
type ValueType = Unlock | null;

@ApplyOptions<ModerationCommand.Options<Type>>({
	aliases: ['k'],
	chatInput: { key: LanguageKeys.Commands.Moderation.ChatInputKick, defaultMemberPermissions: PermissionFlagsBits.KickMembers },
	description: LanguageKeys.Commands.Moderation.KickDescription,
	detailedDescription: LanguageKeys.Commands.Moderation.KickExtended,
	requiredClientPermissions: [PermissionFlagsBits.KickMembers],
	requiredMember: true,
	type: TypeVariation.Kick
})
export class UserModerationCommand extends ModerationCommand<Type, ValueType> {
	protected override async preHandle(source: ModerationCommand.Source) {
		const settings = await readSettings(source.guild);
		return settings.channelsLogsMemberRemove ? { unlock: getModeration(source.guild).createLock() } : null;
	}

	protected override postHandle(_source: ModerationCommand.Source, { preHandled }: ModerationCommand.PostHandleParameters<ValueType>) {
		preHandled?.unlock();
	}

	protected override async checkTargetCanBeModerated(source: ModerationCommand.Source, context: ModerationCommand.HandlerParameters<ValueType>) {
		const member = await super.checkTargetCanBeModerated(source, context);
		if (member && !member.kickable) throw context.t(LanguageKeys.Commands.Moderation.KickNotKickable);
		return member;
	}
}
