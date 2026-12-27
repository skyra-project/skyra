import { readSettings, writeSettings, writeSettingsTransaction, type ReadonlyGuildData } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedUserLanguageT } from '#lib/i18n/translate';
import { SkyraSubcommand } from '#lib/structures';
import { PermissionLevels, type GuildMessage } from '#lib/types';
import { replyPrivately } from '#utils/functions';
import { assertManageableRoles, assertMemberManageableRoles, assertMemberPermissions } from '#utils/moderation-utilities';
import { ApplyOptions } from '@sapphire/decorators';
import { CommandOptionsRunTypeEnum, type ApplicationCommandRegistry } from '@sapphire/framework';
import { send } from '@sapphire/plugin-editable-commands';
import { applyLocalizedBuilder, type TFunction } from '@sapphire/plugin-i18next';
import {
	InteractionContextType,
	PermissionFlagsBits,
	type AutocompleteInteraction,
	type Guild,
	type Role,
	type SlashCommandStringOption
} from 'discord.js';

const Root = LanguageKeys.Commands.Admin;

@ApplyOptions<SkyraSubcommand.Options>({
	aliases: ['rs'],
	description: Root.RoleSetDescription,
	detailedDescription: Root.RoleSetExtended,
	permissionLevel: PermissionLevels.Administrator,
	runIn: [CommandOptionsRunTypeEnum.GuildAny],
	subcommands: [
		{ name: 'add', messageRun: 'add', chatInputRun: 'chatInputAdd' },
		{ name: 'remove', messageRun: 'remove', chatInputRun: 'chatInputRemove' },
		{ name: 'reset', messageRun: 'reset', chatInputRun: 'chatInputReset' },
		{ name: 'list', messageRun: 'list', chatInputRun: 'chatInputList' },
		{ name: 'auto', messageRun: 'auto', default: true }
	]
})
export class UserCommand extends SkyraSubcommand {
	public override registerApplicationCommands(registry: ApplicationCommandRegistry) {
		registry.registerChatInputCommand((builder) =>
			applyLocalizedBuilder(builder, Root.ChatInputRoleSets)
				.setContexts(InteractionContextType.Guild)
				.setDefaultMemberPermissions(PermissionFlagsBits.ManageGuild | PermissionFlagsBits.ManageRoles)
				.addSubcommand((subcommand) =>
					applyLocalizedBuilder(subcommand, Root.ChatInputRoleSetsAdd)
						.addStringOption((option) => this.registerName(option).setRequired(true))
						.addStringOption((option) => applyLocalizedBuilder(option, Root.OptionsRoleSetsRoles).setRequired(true))
				)
				.addSubcommand((subcommand) =>
					applyLocalizedBuilder(subcommand, Root.ChatInputRoleSetsRemove)
						.addStringOption((option) => this.registerName(option).setRequired(true))
						.addStringOption((option) => applyLocalizedBuilder(option, Root.OptionsRoleSetsRoles).setRequired(true))
				)
				.addSubcommand((subcommand) =>
					applyLocalizedBuilder(subcommand, Root.ChatInputRoleSetsReset) //
						.addStringOption((option) => this.registerName(option))
				)
				.addSubcommand((subcommand) => applyLocalizedBuilder(subcommand, Root.ChatInputRoleSetsList))
		);
	}

	public override async autocompleteRun(interaction: AutocompleteInteraction<'cached'>) {
		const query = interaction.options.getFocused().trim().toLowerCase();
		const sets = await this.#getUniqueRoleSets(interaction.guild);
		// Choices are limited to 100 characters, longer names have to be typed:
		const names = sets.map((set) => set.name).filter((name) => name.length <= 100 && name.toLowerCase().includes(query));
		return interaction.respond(names.slice(0, 25).map((name) => ({ name, value: name })));
	}

	public async chatInputAdd(interaction: SkyraSubcommand.Interaction) {
		const t = getSupportedUserLanguageT(interaction);
		const name = interaction.options.getString('name', true);
		assertMemberPermissions(interaction, PermissionFlagsBits.ManageRoles);

		// Claiming a role removes the others in its set, so the member must be able to manage them all:
		const roles = this.resolveRoles(interaction, t);
		const content = await this.addRoles(interaction.guild, t, name, roles, (ids) =>
			assertManageableRoles(interaction, interaction.guild.roles.cache.filter((role) => ids.includes(role.id)).values())
		);
		return replyPrivately(interaction, content, 'role-sets');
	}

	public async chatInputRemove(interaction: SkyraSubcommand.Interaction) {
		const t = getSupportedUserLanguageT(interaction);
		const name = interaction.options.getString('name', true);
		assertMemberPermissions(interaction, PermissionFlagsBits.ManageRoles);

		const roles = this.resolveRoles(interaction, t);
		const sets = await this.#getUniqueRoleSets(interaction.guild);
		if (!sets.some((set) => set.name === name)) this.error(Root.RoleSetResetNotExists, { name });

		const content = await this.removeRoles(interaction.guild, t, name, roles, (ids) => assertMemberManageableRoles(interaction, ids));
		return replyPrivately(interaction, content, 'role-sets');
	}

	public async chatInputReset(interaction: SkyraSubcommand.Interaction) {
		const t = getSupportedUserLanguageT(interaction);
		assertMemberPermissions(interaction, PermissionFlagsBits.ManageRoles);
		const content = await this.resetSets(interaction.guild, t, interaction.options.getString('name'), (ids) =>
			assertMemberManageableRoles(interaction, ids)
		);
		return replyPrivately(interaction, content, 'role-sets');
	}

	public async chatInputList(interaction: SkyraSubcommand.Interaction) {
		const list = await this.handleList(interaction.guild, getSupportedUserLanguageT(interaction));
		return replyPrivately(interaction, list.join('\n'), 'role-sets');
	}

	// This subcommand will always ADD roles in to a existing set OR it will create a new set if that set does not exist
	public async add(message: GuildMessage, args: SkyraSubcommand.Args) {
		const name = await args.pick('string');
		return send(message, await this.addRoles(message.guild, args.t, name, await args.repeat('roleName')));
	}

	// This subcommand will always remove roles from a provided role set.
	public async remove(message: GuildMessage, args: SkyraSubcommand.Args) {
		const name = await args.pick('string');
		return send(message, await this.removeRoles(message.guild, args.t, name, await args.repeat('roleName')));
	}

	public async reset(message: GuildMessage, args: SkyraSubcommand.Args) {
		const name = await args.pick('string').catch(() => null);
		return send(message, await this.resetSets(message.guild, args.t, name));
	}

	// This subcommand will run if a user doesn't type add or remove. The bot will then add AND remove based on whether that role is in the set already.
	public async auto(message: GuildMessage, args: SkyraSubcommand.Args) {
		const name = await args.pick('string');

		// Get all role sets from settings and check if there is an existing set with the name provided by the user
		const sets = await this.#getUniqueRoleSets(message.guild);
		const set = sets.find((set) => set.name === name);

		// If this role set does not exist we have to create it
		if (!set) return send(message, await this.addRoles(message.guild, args.t, name, await args.repeat('roleName')));

		// The role set exists
		const roles = await args.repeat('roleName');
		const newSets = sets.map((set) => {
			if (set.name !== name) return set;
			// Add any role that wasn't in the set that the user provided
			// This will also remove any of the roles that user provided and were already in the set
			const newRoles = set.roles //
				.map((id) => (roles.some((role) => role.id === id) ? null : id))
				.filter((id) => id) as string[];

			for (const role of roles) if (!set.roles.includes(role.id)) newRoles.push(role.id);

			return { name, roles: newRoles };
		});

		await writeSettings(message.guild, { rolesUniqueRoleSets: newSets });
		return send(message, args.t(Root.RoleSetUpdated, { name }));
	}

	// This subcommand will show the user a list of role sets and each role in that set.
	public async list(message: GuildMessage, args: SkyraSubcommand.Args) {
		const list = await this.handleList(message.guild, args.t);
		return send(message, list.join('\n'));
	}

	private registerName(option: SlashCommandStringOption) {
		return applyLocalizedBuilder(option, Root.OptionsRoleSetsName).setAutocomplete(true);
	}

	private resolveRoles(interaction: SkyraSubcommand.Interaction, t: TFunction) {
		const matches = interaction.options.getString('roles', true).matchAll(/\d{17,20}/g);
		const roles = [...new Set([...matches].map(([id]) => interaction.guild.roles.cache.get(id)))].filter((role) => role !== undefined);
		if (roles.length === 0) throw t(Root.RoleSetsNoRoles);
		return roles;
	}

	private async removeRoles(guild: Guild, t: TFunction, name: string, roles: readonly Role[], validate?: (ids: readonly string[]) => void) {
		// Get all rolesets from settings and check if there is an existing set with the name provided by the user
		await writeSettings(guild, (settings) => {
			const removed = new Set(roles.map((role) => role.id));
			validate?.(settings.rolesUniqueRoleSets.filter((set) => set.name === name).flatMap((set) => set.roles.filter((id) => removed.has(id))));

			// The set does exist so we want to only REMOVE provided roles from it
			// Create a new array that we can use to overwrite the existing one in settings
			return {
				rolesUniqueRoleSets: settings.rolesUniqueRoleSets.map((set) =>
					set.name === name ? { name, roles: set.roles.filter((id) => !removed.has(id)) } : set
				)
			};
		});

		return t(Root.RoleSetRemoved, { name, roles: roles.map((role) => role.name) });
	}

	private async resetSets(guild: Guild, t: TFunction, name: string | null, validate?: (ids: readonly string[]) => void) {
		await writeSettings(guild, ({ rolesUniqueRoleSets: sets }) => {
			if (sets.length === 0) this.error(Root.RoleSetResetEmpty);

			if (!name) {
				validate?.(sets.flatMap((set) => set.roles));
				return { rolesUniqueRoleSets: [] };
			}

			// Check if there is an existing set with the name provided by the user
			const arrayIndex = sets.findIndex((set) => set.name === name);
			if (arrayIndex === -1) this.error(Root.RoleSetResetNotExists, { name });

			validate?.(sets[arrayIndex].roles);
			return { rolesUniqueRoleSets: sets.toSpliced(arrayIndex, 1) };
		});

		return name ? t(Root.RoleSetResetGroup, { name }) : t(Root.RoleSetResetAll);
	}

	private async handleList(guild: Guild, t: TFunction) {
		// Get all rolesets from settings
		const sets = await this.#getUniqueRoleSets(guild);
		if (sets.length === 0) this.error(Root.RoleSetNoRoleSets);

		let changed = false;

		const list: string[] = [];
		const guildRoles = guild.roles.cache;
		for (const set of sets) {
			const roles: string[] = [];
			for (const id of set.roles) {
				const role = guildRoles.get(id);
				if (role === undefined) {
					changed = true;
					continue;
				}

				roles.push(role.name);
			}

			if (roles.length === 0) {
				changed = true;
				continue;
			}

			list.push(`💠 **${set.name}**: ${t(LanguageKeys.Globals.AndListValue, { value: roles })}`);
		}

		// If there were changes, scan a second time to clean up the data:
		if (changed) {
			// If after cleaning up, all sets end up empty, reset and return error:
			if (list.length === 0) {
				await writeSettings(guild, { rolesUniqueRoleSets: [] });
				this.error(Root.RoleSetNoRoleSets);
			}

			// Else, clean up:
			await writeSettings(guild, (settings) => ({
				rolesUniqueRoleSets: this.cleanRoleSets(guild, settings)
			}));
		}

		return list;
	}

	private cleanRoleSets(guild: Guild, settings: ReadonlyGuildData) {
		const guildRoles = guild.roles.cache;

		return settings.rolesUniqueRoleSets
			.map((set) => ({ name: set.name, roles: set.roles.filter((role) => guildRoles.has(role)) }))
			.filter((set) => set.roles.length > 0);
	}

	private async addRoles(guild: Guild, t: TFunction, name: string, roles: readonly Role[], validate?: (ids: readonly string[]) => Promise<void>) {
		// Get all rolesets from settings and check if there is an existing set with the name provided by the user
		using trx = await writeSettingsTransaction(guild);

		const entries = trx.settings.rolesUniqueRoleSets;
		const index = entries.findIndex((set) => set.name === name);
		const created = index === -1;

		// If it does not exist we need to create a brand new set, otherwise we want to only ADD new roles in
		const existing = created ? [] : entries[index].roles;
		const entry = { name, roles: [...new Set([...existing, ...roles.map((role) => role.id)])] };
		await validate?.(entry.roles);

		await trx.write({ rolesUniqueRoleSets: created ? entries.concat(entry) : entries.with(index, entry) }).submit();

		const key = created ? Root.RoleSetCreated : Root.RoleSetAdded;
		return t(key, { name, roles: roles.map((role) => role.name) });
	}

	async #getUniqueRoleSets(guild: Guild) {
		const settings = await readSettings(guild);
		return settings.rolesUniqueRoleSets;
	}
}
