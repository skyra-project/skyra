import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedUserLanguageT } from '#lib/i18n/translate';
import { SkyraSubcommand } from '#lib/structures';
import { PermissionLevels, type GuildMessage } from '#lib/types';
import { getStickyRoles } from '#utils/functions';
import { assertMemberManageableRoles, assertMemberPermissions, resolveRoleOption } from '#utils/moderation-utilities';
import { ApplyOptions } from '@sapphire/decorators';
import { CommandOptionsRunTypeEnum, type ApplicationCommandRegistry } from '@sapphire/framework';
import { send } from '@sapphire/plugin-editable-commands';
import { applyLocalizedBuilder, type TFunction } from '@sapphire/plugin-i18next';
import {
	InteractionContextType,
	MessageFlags,
	PermissionFlagsBits,
	type Guild,
	type SlashCommandRoleOption,
	type SlashCommandUserOption,
	type User
} from 'discord.js';

const Root = LanguageKeys.Commands.Management;

@ApplyOptions<SkyraSubcommand.Options>({
	description: LanguageKeys.Commands.Management.StickyRolesDescription,
	detailedDescription: LanguageKeys.Commands.Management.StickyRolesExtended,
	permissionLevel: PermissionLevels.Administrator,
	requiredClientPermissions: [PermissionFlagsBits.ManageRoles],
	runIn: [CommandOptionsRunTypeEnum.GuildAny],
	subcommands: [
		{ name: 'add', messageRun: 'add', chatInputRun: 'chatInputAdd' },
		{ name: 'remove', messageRun: 'remove', chatInputRun: 'chatInputRemove' },
		{ name: 'reset', messageRun: 'reset', chatInputRun: 'chatInputReset' },
		{ name: 'show', messageRun: 'show', chatInputRun: 'chatInputShow', default: true }
	]
})
export class UserCommand extends SkyraSubcommand {
	public override registerApplicationCommands(registry: ApplicationCommandRegistry) {
		const user = (option: SlashCommandUserOption) => applyLocalizedBuilder(option, Root.OptionsStickyRolesUser).setRequired(true);
		const role = (option: SlashCommandRoleOption) => applyLocalizedBuilder(option, Root.OptionsStickyRolesRole).setRequired(true);

		registry.registerChatInputCommand((builder) =>
			applyLocalizedBuilder(builder, Root.ChatInputStickyRoles)
				.setContexts(InteractionContextType.Guild)
				.setDefaultMemberPermissions(PermissionFlagsBits.ManageGuild | PermissionFlagsBits.ManageRoles)
				.addSubcommand((subcommand) =>
					applyLocalizedBuilder(subcommand, Root.ChatInputStickyRolesAdd).addUserOption(user).addRoleOption(role)
				)
				.addSubcommand((subcommand) =>
					applyLocalizedBuilder(subcommand, Root.ChatInputStickyRolesRemove).addUserOption(user).addRoleOption(role)
				)
				.addSubcommand((subcommand) => applyLocalizedBuilder(subcommand, Root.ChatInputStickyRolesReset).addUserOption(user))
				.addSubcommand((subcommand) => applyLocalizedBuilder(subcommand, Root.ChatInputStickyRolesShow).addUserOption(user))
		);
	}

	public async add(message: GuildMessage, args: SkyraSubcommand.Args) {
		const user = await args.pick('userName');
		const role = await args.pick('roleName');
		return send(message, await this.#add(message.guild, args.t, user, role.id));
	}

	public async remove(message: GuildMessage, args: SkyraSubcommand.Args) {
		const user = await args.pick('userName');
		const role = await args.pick('roleName');
		return send(message, await this.#remove(message.guild, args.t, user, role.id));
	}

	public async reset(message: GuildMessage, args: SkyraSubcommand.Args) {
		return send(message, await this.#reset(message.guild, args.t, await args.pick('userName')));
	}

	public async show(message: GuildMessage, args: SkyraSubcommand.Args) {
		return send(message, await this.#show(message.guild, args.t, await args.pick('userName')));
	}

	public async chatInputAdd(interaction: SkyraSubcommand.Interaction) {
		// The user gets the role when they join back, so it needs the same checks as giving it:
		assertMemberPermissions(interaction, PermissionFlagsBits.ManageRoles);
		const role = await resolveRoleOption(interaction);
		return this.#reply(interaction, (t, user) => this.#add(interaction.guild, t, user, role.id));
	}

	public chatInputRemove(interaction: SkyraSubcommand.Interaction) {
		const role = interaction.options.getRole('role', true);
		assertMemberManageableRoles(interaction, [role.id]);
		return this.#reply(interaction, (t, user) => this.#remove(interaction.guild, t, user, role.id));
	}

	public async chatInputReset(interaction: SkyraSubcommand.Interaction) {
		const { id } = interaction.options.getUser('user', true);
		assertMemberManageableRoles(interaction, await getStickyRoles(interaction.guild).fetch(id));
		return this.#reply(interaction, (t, user) => this.#reset(interaction.guild, t, user));
	}

	public chatInputShow(interaction: SkyraSubcommand.Interaction) {
		return this.#reply(interaction, (t, user) => this.#show(interaction.guild, t, user));
	}

	async #reply(interaction: SkyraSubcommand.Interaction, run: (t: TFunction, user: User) => Promise<string>) {
		const content = await run(getSupportedUserLanguageT(interaction), interaction.options.getUser('user', true));
		return interaction.reply({ content, flags: MessageFlags.Ephemeral });
	}

	async #add(guild: Guild, t: TFunction, user: User, roleId: string) {
		await getStickyRoles(guild).add(user.id, roleId);
		return t(Root.StickyRolesAdd, { user: user.username });
	}

	async #remove(guild: Guild, t: TFunction, user: User, roleId: string) {
		const stickyRoles = getStickyRoles(guild);
		const roles = await stickyRoles.fetch(user.id);
		if (!roles.length) this.error(Root.StickyRolesNotExists, { user: user.username });

		await stickyRoles.remove(user.id, roleId);
		return t(Root.StickyRolesRemove, { user: user.username });
	}

	async #reset(guild: Guild, t: TFunction, user: User) {
		const stickyRoles = getStickyRoles(guild);
		const roles = await stickyRoles.fetch(user.id);
		if (!roles.length) this.error(Root.StickyRolesNotExists, { user: user.username });

		await stickyRoles.clear(user.id);
		return t(Root.StickyRolesReset, { user: user.username });
	}

	async #show(guild: Guild, t: TFunction, user: User) {
		const sticky = await getStickyRoles(guild).fetch(user.id);
		if (!sticky.length) this.error(Root.StickyRolesShowEmpty);

		const names = sticky.map((role) => guild.roles.cache.get(role)!.name);
		return t(Root.StickyRolesShowSingle, { user: user.username, roles: names.map((name) => `\`${name}\``) });
	}
}
