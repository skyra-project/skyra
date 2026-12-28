import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedUserLanguageT } from '#lib/i18n/translate';
import { SetUpModerationCommand } from '#lib/moderation';
import type { SkyraCommand } from '#lib/structures';
import type { GuildMessage } from '#lib/types';
import { TypeVariation } from '#utils/moderationConstants';
import { ApplyOptions, RequiresClientPermissions } from '@sapphire/decorators';
import { MessageFlags, PermissionFlagsBits, chatInputApplicationCommandMention } from 'discord.js';

type Type = TypeVariation.Mute;
type ValueType = null;

@ApplyOptions<SetUpModerationCommand.Options<Type>>({
	aliases: ['m'],
	chatInput: { key: LanguageKeys.Commands.Moderation.ChatInputMute, defaultMemberPermissions: PermissionFlagsBits.ModerateMembers },
	description: LanguageKeys.Commands.Moderation.MuteDescription,
	detailedDescription: LanguageKeys.Commands.Moderation.MuteExtended,
	// Overrides the default, `/mute` works without permissions:
	requiredClientPermissions: [],
	type: TypeVariation.Mute
})
export class UserSetUpModerationCommand extends SetUpModerationCommand<Type, ValueType> {
	// Role mutes are being phased out, `/mute` only points to `/timeout`:
	public override registerOptions<Builder extends SetUpModerationCommand.OptionsBuilder>(builder: Builder) {
		return builder;
	}

	// Only the message command gives the role:
	@RequiresClientPermissions(PermissionFlagsBits.ManageRoles)
	public override messageRun(message: GuildMessage, args: SetUpModerationCommand.Args, context: SetUpModerationCommand.RunContext) {
		return super.messageRun(message, args, context);
	}

	public override chatInputRun(interaction: SetUpModerationCommand.Interaction) {
		const timeout = this.store.get('timeout') as SkyraCommand;
		const command = chatInputApplicationCommandMention(timeout.name, timeout.getGlobalCommandId());
		const content = getSupportedUserLanguageT(interaction)(LanguageKeys.Commands.Moderation.MuteUseTimeout, { command });
		return interaction.reply({ content, flags: MessageFlags.Ephemeral });
	}
}
