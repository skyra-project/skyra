import {
	getConfigurableGroups,
	getConfigurableKeys,
	isSchemaKey,
	readSettings,
	remove,
	reset,
	SchemaGroup,
	SchemaKey,
	set,
	writeSettingsTransaction,
	type GuildData,
	type GuildDataKey,
	type ReadonlyGuildData
} from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedUserLanguageT } from '#lib/i18n/translate';
import { SettingsMenu, SkyraArgs, SkyraSubcommand } from '#lib/structures';
import type { GuildMessage } from '#lib/types';
import { PermissionLevels } from '#lib/types';
import { isValidCustomEmoji, isValidSerializedTwemoji, isValidTwemoji } from '#lib/util/functions/emojis';
import { isAdmin, replyPrivately } from '#utils/functions';
import { assertManageableRoles, assertMemberPermissions } from '#utils/moderation-utilities';
import { validateChannelAccess } from '#utils/util';
import { inlineCode } from '@discordjs/builders';
import { ApplyOptions, RequiresClientPermissions } from '@sapphire/decorators';
import { CommandOptionsRunTypeEnum, Resolvers, type ApplicationCommandRegistry, type MessageCommand } from '@sapphire/framework';
import { filter, map, toArray } from '@sapphire/iterator-utilities';
import { send } from '@sapphire/plugin-editable-commands';
import { applyLocalizedBuilder, type TFunction } from '@sapphire/plugin-i18next';
import { isNullish, toTitleCase, type Awaitable } from '@sapphire/utilities';
import {
	ChannelType,
	InteractionContextType,
	PermissionFlagsBits,
	type ApplicationCommandOptionChoiceData,
	type AutocompleteInteraction,
	type Guild,
	type GuildMember,
	type SlashCommandStringOption
} from 'discord.js';

const Root = LanguageKeys.Commands.Admin;
const MaximumChoices = 25;
const MaximumChoiceLength = 100;

/** The settings whose roles Skyra gives to members. */
const AssignableRoleKeys = new Set<GuildDataKey>([
	'rolesInitial',
	'rolesInitialBots',
	'rolesInitialHumans',
	'rolesMuted',
	'rolesPublic',
	'rolesRestrictedAttachment',
	'rolesRestrictedEmbed',
	'rolesRestrictedEmoji',
	'rolesRestrictedReaction',
	'rolesRestrictedVoice'
]);

/** The settings that the dashboard doesn't have either. They have their own commands, or no longer do anything. */
const UnavailableKeys = new Set<GuildDataKey>([
	'commandAutoDelete',
	'disabledCommandsChannels',
	'disableNaturalPrefix',
	'permissionsRoles',
	'permissionsUsers',
	'prefix',
	'reactionRoles',
	'rolesUniqueRoleSets',
	'selfmodAttachmentsHardAction',
	'selfmodAttachmentsHardActionDuration',
	'selfmodAttachmentsSoftAction',
	'selfmodAttachmentsThresholdDuration',
	'selfmodAttachmentsThresholdMaximum',
	'stickyRoles'
]);

/** The settings that no longer do anything. */
const PrefixKeys = new Set<GuildDataKey>(['disableNaturalPrefix', 'prefix']);

/** The settings that decide who can configure Skyra. */
const AccessRoleKeys = new Set<GuildDataKey>(['rolesAdmin', 'rolesModerator']);

/** The settings that decide where the logs go and what they leave out. They can have messages from private channels. */
const LogKeyRegExp = /^(?:channelsLogs|channelsIgnore|messagesIgnoreChannels|events(?!UnknownMessages))/;

/** The types of the settings that hold channels. */
const ChannelTypes = new Set<string>(['categoryOrTextChannel', 'guildCategoryChannel', 'guildTextChannel', 'guildVoiceChannel']);

@ApplyOptions<SkyraSubcommand.Options>({
	aliases: ['settings', 'config', 'configs', 'configuration'],
	description: LanguageKeys.Commands.Admin.ConfDescription,
	detailedDescription: LanguageKeys.Commands.Admin.ConfExtended,
	guarded: true,
	permissionLevel: PermissionLevels.Administrator,
	runIn: [CommandOptionsRunTypeEnum.GuildAny],
	subcommands: [
		{ name: 'set', messageRun: 'set', chatInputRun: 'chatInputSet' },
		{ name: 'add', messageRun: 'set' },
		{ name: 'show', messageRun: 'show', chatInputRun: 'chatInputShow' },
		{ name: 'remove', messageRun: 'remove', chatInputRun: 'chatInputRemove' },
		{ name: 'reset', messageRun: 'reset', chatInputRun: 'chatInputReset' },
		{ name: 'menu', messageRun: 'menu', default: true }
	]
})
export class UserCommand extends SkyraSubcommand {
	public override registerApplicationCommands(registry: ApplicationCommandRegistry) {
		registry.registerChatInputCommand((builder) =>
			applyLocalizedBuilder(builder, Root.ChatInputConf)
				.setContexts(InteractionContextType.Guild)
				.setDefaultMemberPermissions(PermissionFlagsBits.ManageGuild)
				.addSubcommand((subcommand) =>
					applyLocalizedBuilder(subcommand, Root.ChatInputConfShow) //
						.addStringOption((option) => this.#registerKey(option).setRequired(false))
				)
				.addSubcommand((subcommand) =>
					applyLocalizedBuilder(subcommand, Root.ChatInputConfSet)
						.addStringOption((option) => this.#registerKey(option))
						.addStringOption((option) => this.#registerValue(option))
				)
				.addSubcommand((subcommand) =>
					applyLocalizedBuilder(subcommand, Root.ChatInputConfRemove)
						.addStringOption((option) => this.#registerKey(option))
						.addStringOption((option) => this.#registerValue(option))
				)
				.addSubcommand((subcommand) =>
					applyLocalizedBuilder(subcommand, Root.ChatInputConfReset) //
						.addStringOption((option) => this.#registerKey(option))
				)
		);
	}

	public override async autocompleteRun(interaction: AutocompleteInteraction<'cached'>) {
		const focused = interaction.options.getFocused(true);
		const query = focused.value.trim().toLowerCase();
		const choices = focused.name === 'key' ? this.#getKeyChoices() : await this.#getValueChoices(interaction);
		const matches = choices.filter(({ name, value }) => name.toLowerCase().includes(query) && String(value).length <= MaximumChoiceLength);
		return interaction.respond(matches.slice(0, MaximumChoices).map(({ name, value }) => ({ name: name.slice(0, MaximumChoiceLength), value })));
	}

	@RequiresClientPermissions(PermissionFlagsBits.EmbedLinks)
	public menu(message: GuildMessage, args: SkyraSubcommand.Args, context: SkyraSubcommand.RunContext) {
		return new SettingsMenu(message, args.t).init(context);
	}

	public async show(message: GuildMessage, args: SkyraSubcommand.Args) {
		const key = args.finished ? '' : await args.pick('string');
		const content = await this.#show(message.guild, args.t, key);
		return send(message, { content, allowedMentions: { users: [], roles: [] } });
	}

	public async set(message: GuildMessage, args: SkyraSubcommand.Args) {
		const content = await this.#update(message.guild, args, await args.pick('string'), set);
		return send(message, { content, allowedMentions: { users: [], roles: [] } });
	}

	public async remove(message: GuildMessage, args: SkyraSubcommand.Args) {
		const content = await this.#update(message.guild, args, await args.pick('string'), remove);
		return send(message, { content, allowedMentions: { users: [], roles: [] } });
	}

	public async reset(message: GuildMessage, args: SkyraSubcommand.Args) {
		const content = await this.#reset(message.guild, args.t, await args.pick('string'));
		return send(message, { content, allowedMentions: { users: [], roles: [] } });
	}

	public async chatInputShow(interaction: SkyraSubcommand.Interaction) {
		const key = interaction.options.getString('key') ?? '';
		return replyPrivately(
			interaction,
			await this.#show(interaction.guild, getSupportedUserLanguageT(interaction), key, interaction.member),
			'settings'
		);
	}

	public chatInputSet(interaction: SkyraSubcommand.Interaction) {
		return this.#chatInputUpdate(interaction, async (settings, key, args) => {
			const changes = await set(settings, key, args);
			if (AssignableRoleKeys.has(key.property)) await this.#assertRoles(interaction, settings[key.property], changes[key.property]);
			return changes;
		});
	}

	public chatInputRemove(interaction: SkyraSubcommand.Interaction) {
		return this.#chatInputUpdate(interaction, (settings, key, args) => {
			// The suggestions are stored values, which may not be valid input, such as deleted channels:
			const values = settings[key.property] as unknown;
			const index = Array.isArray(values) ? values.indexOf(interaction.options.getString('value', true)) : -1;
			return index === -1 ? remove(settings, key, args) : { [key.property]: (values as unknown[]).toSpliced(index, 1) };
		});
	}

	public async chatInputReset(interaction: SkyraSubcommand.Interaction) {
		const key = interaction.options.getString('key', true);
		await this.#assertAccess(interaction, key);
		return replyPrivately(
			interaction,
			await this.#reset(interaction.guild, getSupportedUserLanguageT(interaction), key, interaction.member),
			'settings'
		);
	}

	async #chatInputUpdate(interaction: SkyraSubcommand.Interaction, update: Update) {
		const key = interaction.options.getString('key', true);
		const value = interaction.options.getString('value', true);
		await this.#assertAccess(interaction, key);
		this.#assertVisibleChannel(interaction, key, value);

		const args = SkyraArgs.fromOption(this as MessageCommand, interaction, value, getSupportedUserLanguageT(interaction));
		return replyPrivately(interaction, await this.#update(interaction.guild, args, key, update, interaction.member), 'settings');
	}

	/**
	 * Ensures only Skyra's administrators choose who is one and who can read the logs, as with the message command and the
	 * dashboard. Discord only checks the permissions of the slash command.
	 */
	async #assertAccess(interaction: SkyraSubcommand.Interaction, path: string) {
		const [, schemaKey] = this.#resolveKey(path);
		const isRestricted = AccessRoleKeys.has(schemaKey.property) || LogKeyRegExp.test(schemaKey.property);
		if (!isRestricted || (await isAdmin(interaction.member))) return;
		this.error(LanguageKeys.Preconditions.Administrator, { command: this });
	}

	/**
	 * Ensures the member can see the channel they wrote, with the same error as for one that doesn't exist.
	 */
	#assertVisibleChannel(interaction: SkyraSubcommand.Interaction, path: string, parameter: string) {
		const [, schemaKey] = this.#resolveKey(path);
		if (!ChannelTypes.has(schemaKey.type)) return;

		const channel = Resolvers.resolveGuildChannel(parameter, interaction.guild).unwrapOr(null);
		if (isNullish(channel) || validateChannelAccess(channel, interaction.member)) return;
		this.error(LanguageKeys.Arguments.GuildChannelError, { parameter });
	}

	/**
	 * Ensures the member could give the added roles, as they would otherwise get Skyra to do it for them.
	 */
	async #assertRoles(interaction: SkyraSubcommand.Interaction, previous: unknown, next: unknown) {
		assertMemberPermissions(interaction, PermissionFlagsBits.ManageRoles);

		const existing = new Set([previous].flat());
		const added = [next].flat().filter((id) => !existing.has(id));
		const roles = added.map((id) => interaction.guild.roles.cache.get(id as string)).filter((role) => role !== undefined);
		await assertManageableRoles(interaction, roles);
	}

	async #show(guild: Guild, t: TFunction, key: string, viewer?: GuildMember) {
		const schemaValue = getConfigurableGroups().getPathString(key.toLowerCase());
		if (schemaValue === null || (isSchemaKey(schemaValue) && PrefixKeys.has(schemaValue.property))) this.error(Root.ConfGetNoExt, { key });

		const settings = await readSettings(guild);
		const output = schemaValue.display(settings, t, viewer);
		if (isSchemaKey(schemaValue)) return t(Root.ConfGet, { key: schemaValue.name, value: output });

		const title = key
			? `: ${key
					.split('.')
					.map((key) => toTitleCase(key))
					.join('/')}`
			: '';
		return t(Root.Conf, { key: title, list: output });
	}

	async #update(guild: Guild, args: SkyraSubcommand.Args, path: string, update: Update, viewer?: GuildMember) {
		const [key, schemaKey] = this.#resolveKey(path);

		using trx = await writeSettingsTransaction(guild);
		await trx.write(await update(trx.settings, schemaKey, args)).submit();

		const response = schemaKey.display(trx.settings, args.t, viewer);
		return args.t(Root.ConfUpdated, { key, response: this.#getTextResponse(response) });
	}

	async #reset(guild: Guild, t: TFunction, path: string, viewer?: GuildMember) {
		const [key, schemaKey] = this.#resolveKey(path);

		using trx = await writeSettingsTransaction(guild);
		await trx.write(reset(schemaKey)).submit();

		return t(Root.ConfReset, { key, value: schemaKey.display(trx.settings, t, viewer) });
	}

	#registerKey(option: SlashCommandStringOption) {
		return applyLocalizedBuilder(option, Root.OptionsConfKey).setRequired(true).setAutocomplete(true);
	}

	#registerValue(option: SlashCommandStringOption) {
		return applyLocalizedBuilder(option, Root.OptionsConfValue).setRequired(true).setAutocomplete(true);
	}

	#getKeyChoices(): ApplicationCommandOptionChoiceData<string>[] {
		return toArray(
			map(
				filter(getConfigurableKeys().values(), (key) => !key.dashboardOnly),
				(key) => ({ name: key.name, value: key.name })
			)
		);
	}

	async #getValueChoices(interaction: AutocompleteInteraction<'cached'>): Promise<ApplicationCommandOptionChoiceData<string>[]> {
		const schemaKey = getConfigurableGroups().getPathString((interaction.options.getString('key') ?? '').toLowerCase());
		if (isNullish(schemaKey) || !isSchemaKey(schemaKey) || schemaKey.dashboardOnly) return [];

		const t = getSupportedUserLanguageT(interaction);
		const { channels, roles } = interaction.guild;
		if (interaction.options.getSubcommand() === 'remove' && schemaKey.array) {
			const settings = await readSettings(interaction.guild);
			const values = settings[schemaKey.property] as readonly unknown[];
			return values
				.filter((value) => typeof value === 'string')
				.filter((value) => {
					const channel = channels.cache.get(value);
					return isNullish(channel) || validateChannelAccess(channel, interaction.member);
				})
				.map((value) => ({ name: schemaKey.stringify(settings, t, value as never), value }));
		}

		const getChannels = (...types: readonly ChannelType[]) =>
			channels.cache
				.filter((channel) => types.includes(channel.type) && validateChannelAccess(channel, interaction.member))
				.map((channel) => ({ name: channel.name, value: channel.id }));
		switch (schemaKey.type) {
			case 'boolean':
				return [
					{ name: t(LanguageKeys.Arguments.BooleanEnabled), value: t(LanguageKeys.Arguments.BooleanTrueOptions)[0] },
					{ name: t(LanguageKeys.Arguments.BooleanDisabled), value: t(LanguageKeys.Arguments.BooleanFalseOptions)[0] }
				];
			case 'language':
				return [...this.container.i18n.languages.keys()].map((name) => ({ name, value: name }));
			case 'role':
				return roles.cache.filter((role) => role.id !== interaction.guildId).map((role) => ({ name: role.name, value: role.id }));
			case 'guildTextChannel':
				return getChannels(ChannelType.GuildText);
			case 'guildVoiceChannel':
				return getChannels(ChannelType.GuildVoice);
			case 'guildCategoryChannel':
				return getChannels(ChannelType.GuildCategory);
			case 'categoryOrTextChannel':
				return getChannels(ChannelType.GuildText, ChannelType.GuildCategory);
			default:
				return [];
		}
	}

	#getTextResponse(response: string) {
		return isValidCustomEmoji(response) || isValidSerializedTwemoji(response) || isValidTwemoji(response) ? response : inlineCode(response);
	}

	#assertKey(value: SchemaGroup | SchemaKey | null, key: string): asserts value is SchemaGroup | SchemaKey {
		if (value === null || (isSchemaKey(value) && UnavailableKeys.has(value.property))) this.error(Root.ConfGetNoExt, { key });
		if (value.dashboardOnly) this.error(LanguageKeys.Settings.DashboardOnlyKey);
	}

	#resolveKey(key: string) {
		const value = getConfigurableGroups().getPathString(key.toLowerCase());
		this.#assertKey(value, key);

		if (isSchemaKey(value)) {
			return [value.name, value as SchemaKey] as const;
		}

		const keys = map(
			filter(value.childValues(), (value) => !value.dashboardOnly),
			(value) => inlineCode(value.name)
		);
		this.error(LanguageKeys.Settings.Gateway.ChooseKey, { keys: toArray(keys) });
	}
}

type Update = (settings: ReadonlyGuildData, key: SchemaKey, args: SkyraArgs) => Awaitable<Partial<GuildData>>;
