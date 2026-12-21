import { readSettings } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { ModerationCommand } from '#lib/moderation';
import { getModeration } from '#utils/functions';
import { TimeOptions, getSeconds, registerDeleteMessagesOption, resolveDeleteMessagesOption } from '#utils/moderation-utilities';
import { TypeVariation, type Unlock } from '#utils/moderationConstants';
import { ApplyOptions } from '@sapphire/decorators';
import { PermissionFlagsBits } from 'discord.js';

type Type = TypeVariation.Ban;
type ValueType = Unlock | null;

@ApplyOptions<ModerationCommand.Options<Type>>({
	aliases: ['b'],
	chatInput: { key: LanguageKeys.Commands.Moderation.ChatInputBan, defaultMemberPermissions: PermissionFlagsBits.BanMembers },
	description: LanguageKeys.Commands.Moderation.BanDescription,
	detailedDescription: LanguageKeys.Commands.Moderation.BanExtended,
	options: TimeOptions,
	requiredClientPermissions: [PermissionFlagsBits.BanMembers],
	type: TypeVariation.Ban
})
export class UserModerationCommand extends ModerationCommand<Type, ValueType> {
	protected override registerExtraOptions(builder: ModerationCommand.OptionsBuilder) {
		registerDeleteMessagesOption(builder);
	}

	protected override async resolveParameters(args: ModerationCommand.Args) {
		return { ...(await super.resolveParameters(args)), seconds: getSeconds(args) };
	}

	protected override async resolveChatInputParameters(interaction: ModerationCommand.Interaction) {
		return { ...(await super.resolveChatInputParameters(interaction)), seconds: resolveDeleteMessagesOption(interaction) };
	}

	protected override async preHandle(source: ModerationCommand.Source) {
		const settings = await readSettings(source.guild);
		return settings.eventsBanAdd ? { unlock: getModeration(source.guild).createLock() } : null;
	}

	protected override getHandleDataContext(_source: ModerationCommand.Source, context: HandlerParameters) {
		return context.seconds;
	}

	protected override postHandle(_source: ModerationCommand.Source, { preHandled }: ModerationCommand.PostHandleParameters<ValueType>) {
		preHandled?.unlock();
	}

	protected override async checkTargetCanBeModerated(source: ModerationCommand.Source, context: ModerationCommand.HandlerParameters<ValueType>) {
		const member = await super.checkTargetCanBeModerated(source, context);
		if (member && !member.bannable) throw context.t(LanguageKeys.Commands.Moderation.BanNotBannable);
		return member;
	}
}

interface HandlerParameters extends ModerationCommand.HandlerParameters<ValueType> {
	seconds: number;
}
