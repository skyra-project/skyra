import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedUserLanguageT } from '#lib/i18n/translate';
import { SkyraCommand } from '#lib/structures';
import type { GuildMessage } from '#lib/types';
import { ApplyOptions } from '@sapphire/decorators';
import type { ApplicationCommandRegistry } from '@sapphire/framework';
import { send } from '@sapphire/plugin-editable-commands';
import { applyLocalizedBuilder } from '@sapphire/plugin-i18next';
import { InteractionContextType, MessageFlags } from 'discord.js';

const Root = LanguageKeys.Commands.Moderation;

@ApplyOptions<SkyraCommand.Options>({
	aliases: ['togglemdm', 'togglemoddm', 'tmdm'],
	description: LanguageKeys.Commands.Moderation.ToggleModerationDmDescription,
	detailedDescription: LanguageKeys.Commands.Moderation.ToggleModerationDmExtended
})
export class UserCommand extends SkyraCommand {
	public override registerApplicationCommands(registry: ApplicationCommandRegistry) {
		registry.registerChatInputCommand((builder) =>
			applyLocalizedBuilder(builder, Root.ChatInputModerationDm)
				.setContexts(InteractionContextType.Guild, InteractionContextType.BotDM)
				.addBooleanOption((option) => applyLocalizedBuilder(option, Root.OptionsModerationDmEnabled).setRequired(true))
		);
	}

	public override async messageRun(message: GuildMessage, args: SkyraCommand.Args) {
		const enabled = await this.container.prisma.user.toggleModerationDirectMessageEnabled(message.author.id);
		const content = args.t(
			enabled
				? LanguageKeys.Commands.Moderation.ToggleModerationDmToggledEnabled
				: LanguageKeys.Commands.Moderation.ToggleModerationDmToggledDisabled
		);
		return send(message, content);
	}

	public override async chatInputRun(interaction: SkyraCommand.ChatInputInteraction) {
		const enabled = interaction.options.getBoolean('enabled', true);
		await this.container.prisma.user.setModerationDirectMessageEnabled(interaction.user.id, enabled);

		const t = getSupportedUserLanguageT(interaction);
		const content = t(enabled ? Root.ToggleModerationDmToggledEnabled : Root.ToggleModerationDmToggledDisabled);
		return interaction.reply({ content, flags: MessageFlags.Ephemeral });
	}
}
