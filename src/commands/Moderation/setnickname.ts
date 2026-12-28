import { LanguageKeys } from '#lib/i18n/languageKeys';
import { ModerationCommand } from '#lib/moderation';
import { TypeVariation } from '#utils/moderationConstants';
import { ApplyOptions } from '@sapphire/decorators';
import { applyLocalizedBuilder } from '@sapphire/plugin-i18next';
import { PermissionFlagsBits } from 'discord.js';

type Type = TypeVariation.SetNickname;
type ValueType = null;

@ApplyOptions<ModerationCommand.Options<Type>>({
	aliases: ['sn'],
	chatInput: { key: LanguageKeys.Commands.Moderation.ChatInputNickname, defaultMemberPermissions: PermissionFlagsBits.ManageNicknames },
	description: LanguageKeys.Commands.Moderation.SetNicknameDescription,
	detailedDescription: LanguageKeys.Commands.Moderation.SetNicknameExtended,
	requiredClientPermissions: [PermissionFlagsBits.ManageNicknames],
	type: TypeVariation.SetNickname,
	requiredMember: true
})
export class UserModerationCommand extends ModerationCommand<Type, ValueType> {
	protected override async resolveParameters(args: ModerationCommand.Args) {
		return {
			targets: await this.resolveParametersUser(args),
			nickname: args.finished ? null : await args.pick('string'),
			duration: await this.resolveParametersDuration(args),
			reason: await this.resolveParametersReason(args)
		};
	}

	protected override registerExtraOptions(builder: ModerationCommand.OptionsBuilder) {
		builder.addStringOption((option) => applyLocalizedBuilder(option, LanguageKeys.Commands.Moderation.OptionsNickname).setMaxLength(32));
	}

	protected override async resolveChatInputParameters(interaction: ModerationCommand.Interaction) {
		return { ...(await super.resolveChatInputParameters(interaction)), nickname: interaction.options.getString('nickname') };
	}

	protected override getHandleDataContext(_source: ModerationCommand.Source, context: HandlerParameters) {
		return context.nickname;
	}

	protected override getActionStatusKey(context: HandlerParameters) {
		return context.nickname === null ? LanguageKeys.Moderation.ActionIsNotActiveNickname : LanguageKeys.Moderation.ActionIsActiveNickname;
	}
}

interface HandlerParameters extends ModerationCommand.HandlerParameters<ValueType> {
	nickname: string | null;
}
