import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedLanguageT } from '#lib/i18n/translate';
import { SkyraCommand } from '#lib/structures';
import { PermissionLevels, type GuildMessage } from '#lib/types';
import { PermissionsBits } from '#utils/bits';
import { BrandingColors } from '#utils/constants';
import { EmbedBuilder } from '@discordjs/builders';
import { ApplyOptions } from '@sapphire/decorators';
import { CommandOptionsRunTypeEnum, type ApplicationCommandRegistry } from '@sapphire/framework';
import { send } from '@sapphire/plugin-editable-commands';
import { applyLocalizedBuilder, type TFunction } from '@sapphire/plugin-i18next';
import { InteractionContextType, PermissionFlagsBits, type Role } from 'discord.js';

const Root = LanguageKeys.Commands.Management;

@ApplyOptions<SkyraCommand.Options>({
	description: LanguageKeys.Commands.Management.RoleInfoDescription,
	detailedDescription: LanguageKeys.Commands.Management.RoleInfoExtended,
	permissionLevel: PermissionLevels.Moderator,
	requiredClientPermissions: [PermissionFlagsBits.EmbedLinks],
	runIn: [CommandOptionsRunTypeEnum.GuildAny]
})
export class UserCommand extends SkyraCommand {
	public override registerApplicationCommands(registry: ApplicationCommandRegistry) {
		registry.registerChatInputCommand((builder) =>
			applyLocalizedBuilder(builder, Root.ChatInputRoleInfo)
				.setContexts(InteractionContextType.Guild)
				.setDefaultMemberPermissions(PermissionFlagsBits.BanMembers)
				.addRoleOption((option) => applyLocalizedBuilder(option, Root.OptionsRoleInfoRole))
		);
	}

	public override async messageRun(message: GuildMessage, args: SkyraCommand.Args) {
		const role = args.finished ? message.member.roles.highest : await args.pick('roleName');
		return send(message, { embeds: [this.#getEmbed(args.t, role)] });
	}

	public override chatInputRun(interaction: SkyraCommand.ChatInputInteraction) {
		const role = interaction.options.getRole('role') ?? interaction.member.roles.highest;
		return interaction.reply({ embeds: [this.#getEmbed(getSupportedLanguageT(interaction), role)] });
	}

	#getEmbed(t: TFunction, role: Role) {
		const roleInfoTitles = t(Root.RoleInfoTitles);

		const permissions = role.permissions.bitfield;
		const permissionsString = PermissionsBits.has(permissions, PermissionFlagsBits.Administrator)
			? t(Root.RoleInfoAll)
			: permissions > 0n
				? PermissionsBits.toArray(permissions)
						.map((name) => `+ ${t(`permissions:${name}`)}`)
						.join('\n')
				: t(Root.RoleInfoNoPermissions);

		const description = t(Root.RoleInfoData, {
			role,
			hoisted: t(role.hoist ? LanguageKeys.Globals.Yes : LanguageKeys.Globals.No),
			mentionable: t(role.mentionable ? LanguageKeys.Globals.Yes : LanguageKeys.Globals.No)
		});

		return new EmbedBuilder()
			.setColor(role.color || BrandingColors.Secondary)
			.setTitle(`${role.name} [${role.id}]`)
			.setDescription(description)
			.addFields({ name: roleInfoTitles.PERMISSIONS, value: permissionsString });
	}
}
