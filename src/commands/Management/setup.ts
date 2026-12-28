import { readSettings } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedUserLanguageT } from '#lib/i18n/translate';
import { getAction } from '#lib/moderation';
import { SkyraCommand } from '#lib/structures';
import { PermissionLevels, type GuildMessage } from '#lib/types';
import { assertMemberPermissions, resolveRoleOption } from '#utils/moderation-utilities';
import { TypeVariation } from '#utils/moderationConstants';
import { ApplyOptions } from '@sapphire/decorators';
import { CommandOptionsRunTypeEnum, type ApplicationCommandRegistry } from '@sapphire/framework';
import { send } from '@sapphire/plugin-editable-commands';
import { applyLocalizedBuilder, createLocalizedChoice } from '@sapphire/plugin-i18next';
import { InteractionContextType, MessageFlags, PermissionFlagsBits, roleMention } from 'discord.js';

const Root = LanguageKeys.Commands.Moderation;
const RootModeration = LanguageKeys.Moderation;

type RestrictionType =
	| TypeVariation.RestrictedAttachment
	| TypeVariation.RestrictedEmbed
	| TypeVariation.RestrictedEmoji
	| TypeVariation.RestrictedReaction
	| TypeVariation.RestrictedVoice;

@ApplyOptions<SkyraCommand.Options>({
	description: LanguageKeys.Commands.Shared.SlashOnlyErrorMessage,
	detailedDescription: LanguageKeys.Commands.Shared.SlashOnlyDetailedDescription,
	hidden: true,
	permissionLevel: PermissionLevels.Administrator,
	requiredClientPermissions: [PermissionFlagsBits.ManageRoles, PermissionFlagsBits.ManageChannels],
	runIn: [CommandOptionsRunTypeEnum.GuildAny]
})
export class UserCommand extends SkyraCommand {
	public override registerApplicationCommands(registry: ApplicationCommandRegistry) {
		registry.registerChatInputCommand((builder) =>
			applyLocalizedBuilder(builder, Root.ChatInputSetup)
				.setContexts(InteractionContextType.Guild)
				.setDefaultMemberPermissions(PermissionFlagsBits.ManageGuild | PermissionFlagsBits.ManageRoles | PermissionFlagsBits.ManageChannels)
				.addSubcommand((subcommand) =>
					applyLocalizedBuilder(subcommand, Root.ChatInputSetupRestrictionRole)
						.addIntegerOption((option) =>
							applyLocalizedBuilder(option, Root.OptionsRestrictionType)
								.setRequired(true)
								.addChoices(
									createLocalizedChoice(RootModeration.TypeRestrictedAttachment, { value: TypeVariation.RestrictedAttachment }),
									createLocalizedChoice(RootModeration.TypeRestrictedEmbed, { value: TypeVariation.RestrictedEmbed }),
									createLocalizedChoice(RootModeration.TypeRestrictedEmoji, { value: TypeVariation.RestrictedEmoji }),
									createLocalizedChoice(RootModeration.TypeRestrictedReaction, { value: TypeVariation.RestrictedReaction }),
									createLocalizedChoice(RootModeration.TypeRestrictedVoice, { value: TypeVariation.RestrictedVoice })
								)
						)
						.addRoleOption((option) => applyLocalizedBuilder(option, Root.OptionsRestrictionRole))
				)
		);
	}

	public override messageRun(message: GuildMessage, args: SkyraCommand.Args) {
		return send(message, args.t(LanguageKeys.Commands.Shared.SlashOnlyErrorMessage));
	}

	public override async chatInputRun(interaction: SkyraCommand.ChatInputInteraction) {
		assertMemberPermissions(interaction, PermissionFlagsBits.ManageRoles | PermissionFlagsBits.ManageChannels);

		const { guild } = interaction;
		const action = getAction(interaction.options.getInteger('type', true) as RestrictionType);
		const selected = interaction.options.getRole('role') ? await resolveRoleOption(interaction) : null;

		await interaction.deferReply({ flags: MessageFlags.Ephemeral });

		// Without a role, the channels are updated for the one already configured, if any:
		const settings = await readSettings(guild);
		if (selected) action.assertReplaceableRole(settings, selected);

		const configured = guild.roles.cache.get(settings[action.roleKey] ?? '');
		const role = selected ?? configured ?? (await action.createRole(guild, interaction.user));
		const skipped = await action.updateChannelsOverrides(guild, role);

		// The channels must be ready before the restricted members are moved to the new role:
		const failed = selected ? await action.replaceRole(guild, selected, interaction.user, skipped) : 0;

		const t = getSupportedUserLanguageT(interaction);
		const content = [t(Root.SetupRestrictionRoleSuccess, { role: roleMention(role.id) })];
		if (failed > 0) content.push(t(Root.SetupRestrictionRoleFailed, { count: failed, role: roleMention(role.id) }));
		if (skipped.length > 0) {
			content.push(action.formatSkippedChannels(t, role, skipped), t(Root.SetupRestrictionRoleRetry));
		}
		return interaction.editReply({ content: content.join('\n') });
	}
}
