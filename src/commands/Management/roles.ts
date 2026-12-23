import { readSettings, writeSettings, type ReadonlyGuildData } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedLanguageT, getSupportedUserLanguageT } from '#lib/i18n/translate';
import { SkyraCommand } from '#lib/structures';
import type { GuildMessage } from '#lib/types';
import { minutes } from '#utils/common';
import { BrandingColors } from '#utils/constants';
import { getColor, sendLoadingMessage } from '#utils/util';
import { ApplyOptions } from '@sapphire/decorators';
import { PaginatedMessage } from '@sapphire/discord.js-utilities';
import { CommandOptionsRunTypeEnum, type ApplicationCommandRegistry } from '@sapphire/framework';
import { send } from '@sapphire/plugin-editable-commands';
import { applyLocalizedBuilder, fetchT, type TFunction } from '@sapphire/plugin-i18next';
import { chunk } from '@sapphire/utilities';
import {
	EmbedBuilder,
	InteractionContextType,
	MessageFlags,
	PermissionFlagsBits,
	type AutocompleteInteraction,
	type Guild,
	type GuildMember,
	type Role
} from 'discord.js';

const Root = LanguageKeys.Commands.Management;

@ApplyOptions<SkyraCommand.Options>(
	SkyraCommand.PaginatedOptions({
		aliases: ['pr', 'role', 'public-roles', 'public-role'],
		description: LanguageKeys.Commands.Management.RolesDescription,
		detailedDescription: LanguageKeys.Commands.Management.RolesExtended,
		requiredClientPermissions: [PermissionFlagsBits.ManageRoles],
		runIn: [CommandOptionsRunTypeEnum.GuildAny]
	})
)
export class UserPaginatedMessageCommand extends SkyraCommand {
	public override registerApplicationCommands(registry: ApplicationCommandRegistry) {
		registry.registerChatInputCommand((builder) =>
			applyLocalizedBuilder(builder, Root.ChatInputRoles)
				.setContexts(InteractionContextType.Guild)
				.addSubcommand((subcommand) => applyLocalizedBuilder(subcommand, Root.ChatInputRolesList))
				.addSubcommand((subcommand) =>
					applyLocalizedBuilder(subcommand, Root.ChatInputRolesToggle).addStringOption((option) =>
						applyLocalizedBuilder(option, Root.OptionsRolesRole).setRequired(true).setAutocomplete(true)
					)
				)
		);
	}

	public override async autocompleteRun(interaction: AutocompleteInteraction<'cached'>) {
		const query = interaction.options.getFocused().trim().toLowerCase();
		const { rolesPublic } = await readSettings(interaction.guild);
		const roles = rolesPublic
			.map((id) => interaction.guild.roles.cache.get(id))
			.filter((role) => role?.name.toLowerCase().includes(query)) as Role[];
		return interaction.respond(roles.slice(0, 25).map((role) => ({ name: role.name, value: role.id })));
	}

	public override async chatInputRun(interaction: SkyraCommand.ChatInputInteraction) {
		const settings = await readSettings(interaction.guild);
		if (!settings.rolesPublic.length) this.error(Root.RolesListEmpty);

		if (interaction.options.getSubcommand() === 'list') {
			await interaction.deferReply();
			const color = interaction.member.displayColor || BrandingColors.Primary;
			const display = await this.getDisplay(interaction.guild, getSupportedLanguageT(interaction), settings.rolesPublic, color);
			return display.run(interaction, interaction.user);
		}

		const t = getSupportedUserLanguageT(interaction);
		const role = this.resolvePublicRole(interaction.guild, settings.rolesPublic, interaction.options.getString('role', true));
		if (!role) throw t(Root.RolesNotFound);

		await interaction.deferReply({ flags: MessageFlags.Ephemeral });
		return interaction.editReply({ content: await this.toggle(interaction.member, [role], settings, t) });
	}

	public override async messageRun(message: GuildMessage, args: SkyraCommand.Args) {
		const settings = await readSettings(message.guild);

		const { rolesPublic } = settings;
		if (!rolesPublic.length) this.error(LanguageKeys.Commands.Management.RolesListEmpty);

		// If no argument was provided then show the list of available roles
		if (args.finished) return this.list(message, args.t, rolesPublic);

		const roles = [...new Set(await args.repeat('roleName', { filter: (role: Role) => rolesPublic.includes(role.id) }))];

		// Otherwise start process of claiming a role
		return send(message, await this.toggle(message.member, roles, settings, args.t));
	}

	private resolvePublicRole(guild: Guild, publicRoles: readonly string[], query: string) {
		// The value is an ID when an autocomplete choice was picked, and a name when it was typed:
		const name = query.toLowerCase();
		const roles = publicRoles.map((id) => guild.roles.cache.get(id));
		return roles.find((role) => role?.id === query) ?? roles.find((role) => role?.name.toLowerCase() === name);
	}

	private async toggle(member: GuildMember, roles: readonly Role[], settings: ReadonlyGuildData, t: TFunction) {
		const { guild } = member;
		const { rolesPublic } = settings;
		const memberRoles = new Set(member.roles.cache.keys());

		// Remove the everyone role
		memberRoles.delete(guild.id);

		const filterRoles = new Set(roles);
		const unlistedRoles: string[] = [];
		const unmanageable: string[] = [];
		const addedRoles: string[] = [];
		const removedRoles: string[] = [];
		const { position } = guild.members.me!.roles.highest;

		for (const role of filterRoles) {
			if (!role) continue;
			if (!rolesPublic.includes(role.id)) {
				unlistedRoles.push(role.name);
			} else if (position <= role.position) {
				unmanageable.push(role.name);
			} else if (memberRoles.has(role.id)) {
				memberRoles.delete(role.id);
				removedRoles.push(role.name);
			} else {
				memberRoles.add(role.id);
				addedRoles.push(role.name);

				for (const set of settings.rolesUniqueRoleSets) {
					// If the set does not have the role being added skip to next set
					if (!set.roles.includes(role.id)) continue;

					for (const id of set.roles) {
						// If this role is the role being added skip
						if (role.id === id) continue;

						if (memberRoles.has(id)) {
							// If the member has this role we need to delete it
							memberRoles.delete(id);
							// get to the role object so we can get the name of the role to show the user it was removed
							const roleToRemove = guild.roles.cache.get(id)!;
							removedRoles.push(roleToRemove.name);
						}
					}
				}
			}
		}

		const actualInitialRole = settings.rolesInitial ?? (member.user.bot ? settings.rolesInitialBots : settings.rolesInitialHumans);
		// If the guild requests to remove the initial role upon claiming, remove the initial role
		if (actualInitialRole && settings.rolesRemoveInitial && addedRoles.length) {
			// If the role was deleted, remove it from the settings
			if (!guild.roles.cache.has(actualInitialRole)) {
				await writeSettings(guild, { rolesInitial: null }).catch((error) => this.container.logger.fatal(error));
			} else if (member.roles.cache.has(actualInitialRole)) {
				memberRoles.delete(actualInitialRole);
			}
		}

		// Apply the roles
		if (removedRoles.length || addedRoles.length) {
			await member.roles.set([...memberRoles], (await fetchT(guild))(Root.RolesAuditLog));
		}

		const output: string[] = [];
		if (unlistedRoles.length) output.push(t(LanguageKeys.Commands.Management.RolesNotPublic, { roles: unlistedRoles.join('`, `') }));
		if (unmanageable.length) output.push(t(LanguageKeys.Commands.Management.RolesNotManageable, { roles: unmanageable.join('`, `') }));
		if (removedRoles.length) output.push(t(LanguageKeys.Commands.Management.RolesRemoved, { roles: removedRoles.join('`, `') }));
		if (addedRoles.length) output.push(t(LanguageKeys.Commands.Management.RolesAdded, { roles: addedRoles.join('`, `') }));

		return output.join('\n');
	}

	private async list(message: GuildMessage, t: TFunction, publicRoles: readonly string[]) {
		const display = await this.getDisplay(message.guild, t, publicRoles, getColor(message));
		const response = await sendLoadingMessage(message, t);
		await display.run(response, message.author);
		return response;
	}

	private async getDisplay(guild: Guild, t: TFunction, publicRoles: readonly string[], color: number) {
		const remove: string[] = [];
		const roles: string[] = [];
		for (const roleId of publicRoles) {
			const role = guild.roles.cache.get(roleId);
			if (role) roles.push(role.name);
			else remove.push(roleId);
		}

		// Automatic role deletion
		if (remove.length) {
			const allRoles = new Set(publicRoles);
			for (const role of remove) allRoles.delete(role);
			await writeSettings(guild, { rolesPublic: [...allRoles] });
		}

		// There's the possibility all roles could be inexistent, therefore the system
		// would filter and remove them all, causing this to be empty.
		if (!roles.length) this.error(LanguageKeys.Commands.Management.RolesListEmpty);

		const display = new PaginatedMessage({
			template: new EmbedBuilder() //
				.setColor(color)
				.setTitle(t(LanguageKeys.Commands.Management.RolesListTitle))
		});

		display.setIdle(minutes(5));
		for (const page of chunk(roles, 10)) {
			display.addPageEmbed((embed) => embed.setDescription(page.join('\n')));
		}

		return display;
	}
}
