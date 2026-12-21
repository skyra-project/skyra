import {
	getConfigurableGroups,
	getConfigurableKeys,
	isSchemaKey,
	readSettings,
	remove,
	reset,
	SchemaKey,
	set,
	writeSettingsTransaction
} from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedUserLanguageT } from '#lib/i18n/translate';
import { SettingsMenu, SkyraArgs, SkyraSubcommand } from '#lib/structures';
import type { GuildMessage } from '#lib/types';
import { PermissionLevels } from '#lib/types';
import { isValidCustomEmoji, isValidSerializedTwemoji, isValidTwemoji } from '#lib/util/functions/emojis';
import { inlineCode } from '@discordjs/builders';
import { ApplyOptions, RequiresClientPermissions } from '@sapphire/decorators';
import { CommandOptionsRunTypeEnum, type ApplicationCommandRegistry, type MessageCommand } from '@sapphire/framework';
import { filter, map, toArray } from '@sapphire/iterator-utilities';
import { send } from '@sapphire/plugin-editable-commands';
import { applyLocalizedBuilder, type TFunction } from '@sapphire/plugin-i18next';
import { isNullish, toTitleCase } from '@sapphire/utilities';
import {
	ChannelType,
	InteractionContextType,
	MessageFlags,
	PermissionFlagsBits,
	type ApplicationCommandOptionChoiceData,
	type AutocompleteInteraction,
	type Guild,
	type SlashCommandStringOption
} from 'discord.js';

const Root = LanguageKeys.Commands.Admin;
const MaximumChoices = 25;
const MaximumChoiceLength = 100;
const MaximumContentLength = 2000;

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
		return this.#reply(interaction, await this.#show(interaction.guild, getSupportedUserLanguageT(interaction), key));
	}

	public chatInputSet(interaction: SkyraSubcommand.Interaction) {
		return this.#chatInputUpdate(interaction, set);
	}

	public chatInputRemove(interaction: SkyraSubcommand.Interaction) {
		return this.#chatInputUpdate(interaction, remove);
	}

	public async chatInputReset(interaction: SkyraSubcommand.Interaction) {
		const key = interaction.options.getString('key', true);
		return this.#reply(interaction, await this.#reset(interaction.guild, getSupportedUserLanguageT(interaction), key));
	}

	async #chatInputUpdate(interaction: SkyraSubcommand.Interaction, update: Update) {
		const value = interaction.options.getString('value', true);
		const args = SkyraArgs.fromOption(this as MessageCommand, interaction, value, getSupportedUserLanguageT(interaction));
		return this.#reply(interaction, await this.#update(interaction.guild, args, interaction.options.getString('key', true), update));
	}

	#reply(interaction: SkyraSubcommand.Interaction, content: string) {
		// Long lists, such as the filtered words, do not fit in a message:
		if (content.length > MaximumContentLength) {
			return interaction.reply({ files: [{ attachment: Buffer.from(content), name: 'settings.txt' }], flags: MessageFlags.Ephemeral });
		}

		return interaction.reply({ content, flags: MessageFlags.Ephemeral });
	}

	async #show(guild: Guild, t: TFunction, key: string) {
		const schemaValue = getConfigurableGroups().getPathString(key.toLowerCase());
		if (schemaValue === null) this.error(Root.ConfGetNoExt, { key });

		const settings = await readSettings(guild);
		const output = schemaValue.display(settings, t);
		if (isSchemaKey(schemaValue)) return t(Root.ConfGet, { key: schemaValue.name, value: output });

		const title = key
			? `: ${key
					.split('.')
					.map((key) => toTitleCase(key))
					.join('/')}`
			: '';
		return t(Root.Conf, { key: title, list: output });
	}

	async #update(guild: Guild, args: SkyraSubcommand.Args, path: string, update: Update) {
		const [key, schemaKey] = this.#resolveKey(path);

		using trx = await writeSettingsTransaction(guild);
		await trx.write(await update(trx.settings, schemaKey, args)).submit();

		const response = schemaKey.display(trx.settings, args.t);
		return args.t(Root.ConfUpdated, { key, response: this.#getTextResponse(response) });
	}

	async #reset(guild: Guild, t: TFunction, path: string) {
		const [key, schemaKey] = this.#resolveKey(path);

		using trx = await writeSettingsTransaction(guild);
		await trx.write(reset(schemaKey)).submit();

		return t(Root.ConfReset, { key, value: schemaKey.display(trx.settings, t) });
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
		if (interaction.options.getSubcommand() === 'remove' && schemaKey.array) {
			const settings = await readSettings(interaction.guild);
			const values = settings[schemaKey.property] as readonly unknown[];
			return values
				.filter((value) => typeof value === 'string')
				.map((value) => ({ name: schemaKey.stringify(settings, t, value as never), value }));
		}

		const { channels, roles } = interaction.guild;
		const getChannels = (...types: readonly ChannelType[]) =>
			channels.cache.filter((channel) => types.includes(channel.type)).map((channel) => ({ name: channel.name, value: channel.id }));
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

	#resolveKey(key: string) {
		const value = getConfigurableGroups().getPathString(key.toLowerCase());
		if (isNullish(value) || value.dashboardOnly) {
			this.error(Root.ConfGetNoExt, { key });
		}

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

type Update = typeof set | typeof remove;
