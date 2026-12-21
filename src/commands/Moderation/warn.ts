import { LanguageKeys } from '#lib/i18n/languageKeys';
import { ModerationCommand } from '#lib/moderation';
import { TypeVariation } from '#utils/moderationConstants';
import { ApplyOptions } from '@sapphire/decorators';
import { PermissionFlagsBits } from 'discord.js';

type Type = TypeVariation.Warning;
type ValueType = null;

@ApplyOptions<ModerationCommand.Options<Type>>({
	aliases: ['w', 'warning'],
	chatInput: { key: LanguageKeys.Commands.Moderation.ChatInputWarn, defaultMemberPermissions: PermissionFlagsBits.ModerateMembers },
	description: LanguageKeys.Commands.Moderation.WarnDescription,
	detailedDescription: LanguageKeys.Commands.Moderation.WarnExtended,
	requiredMember: true,
	type: TypeVariation.Warning
})
export class UserModerationCommand extends ModerationCommand<Type, ValueType> {}
