import { LanguageKeys } from '#lib/i18n/languageKeys';
import { ModerationCommand } from '#lib/moderation';
import { TypeVariation } from '#utils/moderationConstants';
import { ApplyOptions } from '@sapphire/decorators';
import { PermissionFlagsBits } from 'discord.js';

type Type = TypeVariation.Timeout;
type ValueType = null;

@ApplyOptions<ModerationCommand.Options<Type>>({
	chatInput: { key: LanguageKeys.Commands.Moderation.ChatInputTimeout, defaultMemberPermissions: PermissionFlagsBits.ModerateMembers },
	description: LanguageKeys.Commands.Moderation.TimeoutApplyDescription,
	detailedDescription: LanguageKeys.Commands.Moderation.TimeoutApplyExtended,
	requiredClientPermissions: [PermissionFlagsBits.ModerateMembers],
	requiredMember: true,
	type: TypeVariation.Timeout
})
export class UserModerationCommand extends ModerationCommand<Type, ValueType> {
	protected override async checkTargetCanBeModerated(source: ModerationCommand.Source, context: ModerationCommand.HandlerParameters<ValueType>) {
		const member = await super.checkTargetCanBeModerated(source, context);
		if (member && !member.moderatable) throw context.t(LanguageKeys.Commands.Moderation.TimeoutNotModeratable);
		return member;
	}
}
