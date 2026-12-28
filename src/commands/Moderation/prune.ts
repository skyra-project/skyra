import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedUserLanguageT } from '#lib/i18n/translate';
import { SkyraCommand } from '#lib/structures';
import { PermissionLevels, type GuildMessage } from '#lib/types';
import { urlRegex } from '#utils/Links/UrlRegex';
import { days, resolveOnErrorCodes, seconds } from '#utils/common';
import { andMix, type BooleanFn } from '#utils/common/comparators';
import { getLogger, sendTemporaryMessage } from '#utils/functions';
import { parseMessageReference, resolveTimeSpan } from '#utils/resolvers';
import { getImageUrl } from '#utils/util';
import { ApplyOptions } from '@sapphire/decorators';
import { Args, Argument, CommandOptionsRunTypeEnum, type ApplicationCommandRegistry } from '@sapphire/framework';
import { applyLocalizedBuilder, createLocalizedChoice } from '@sapphire/plugin-i18next';
import { isNullish, isNullishOrEmpty } from '@sapphire/utilities';
import {
	Collection,
	InteractionContextType,
	MessageFlags,
	PermissionFlagsBits,
	RESTJSONErrorCodes,
	type GuildTextBasedChannel,
	type Snowflake
} from 'discord.js';

const Root = LanguageKeys.Commands.Moderation;
const MaximumAge = days(14);

type ContentFilter = 'attachments' | 'images' | 'bots' | 'humans' | 'invites' | 'links' | 'skyra';

const enum Position {
	Before,
	After
}

const attachmentsFlags = ['f', 'file', 'files', 'upload', 'uploads'] as const;
const imageFlags = ['img', 'image', 'images'] as const;
const authorFlags = ['a', 'author', 'me'] as const;
const botsFlags = ['b', 'bot', 'bots'] as const;
const humansFlags = ['h', 'human', 'humans'] as const;
const invitesFlags = ['i', 'inv', 'invite', 'invites'] as const;
const linksFlags = ['l', 'link', 'links'] as const;
const youFlags = ['y', 'you', 'skyra'] as const;
const pinsFlags = ['p', 'pin', 'pins'] as const;
const silentFlags = ['s', 'silent'] as const;
const ageOptions = ['age'] as const;
const includesOptions = ['include', 'includes', 'contain', 'contains'] as const;

@ApplyOptions<SkyraCommand.Options>({
	aliases: ['purge', 'nuke', 'sweep'],
	description: LanguageKeys.Commands.Moderation.PruneDescription,
	detailedDescription: LanguageKeys.Commands.Moderation.PruneExtended,
	flags: [
		...attachmentsFlags,
		...imageFlags,
		...authorFlags,
		...botsFlags,
		...humansFlags,
		...invitesFlags,
		...linksFlags,
		...youFlags,
		...pinsFlags,
		...silentFlags
	],
	options: [...ageOptions, ...includesOptions],
	permissionLevel: PermissionLevels.Moderator,
	requiredClientPermissions: [PermissionFlagsBits.ManageMessages, PermissionFlagsBits.ReadMessageHistory, PermissionFlagsBits.EmbedLinks],
	runIn: [CommandOptionsRunTypeEnum.GuildAny]
})
export class UserCommand extends SkyraCommand {
	public override registerApplicationCommands(registry: ApplicationCommandRegistry) {
		registry.registerChatInputCommand((builder) =>
			applyLocalizedBuilder(builder, Root.ChatInputPrune)
				.setContexts(InteractionContextType.Guild)
				.setDefaultMemberPermissions(PermissionFlagsBits.ManageMessages)
				.addIntegerOption((option) =>
					applyLocalizedBuilder(option, Root.OptionsPruneAmount).setMinValue(1).setMaxValue(100).setRequired(true)
				)
				.addUserOption((option) => applyLocalizedBuilder(option, Root.OptionsPruneUser))
				.addStringOption((option) =>
					applyLocalizedBuilder(option, Root.OptionsPruneFilter).addChoices(
						createLocalizedChoice(Root.PruneFilterAttachments, { value: 'attachments' }),
						createLocalizedChoice(Root.PruneFilterImages, { value: 'images' }),
						createLocalizedChoice(Root.PruneFilterBots, { value: 'bots' }),
						createLocalizedChoice(Root.PruneFilterHumans, { value: 'humans' }),
						createLocalizedChoice(Root.PruneFilterInvites, { value: 'invites' }),
						createLocalizedChoice(Root.PruneFilterLinks, { value: 'links' }),
						createLocalizedChoice(Root.PruneFilterSkyra, { value: 'skyra' })
					)
				)
				.addStringOption((option) => applyLocalizedBuilder(option, Root.OptionsPruneContains).setMaxLength(100))
				.addBooleanOption((option) => applyLocalizedBuilder(option, Root.OptionsPruneIncludePins))
				.addStringOption((option) => applyLocalizedBuilder(option, Root.OptionsPruneBefore).setMaxLength(150))
				.addStringOption((option) => applyLocalizedBuilder(option, Root.OptionsPruneAfter).setMaxLength(150))
				.addStringOption((option) => applyLocalizedBuilder(option, Root.OptionsPruneAge).setMaxLength(50))
		);
	}

	public override async chatInputRun(interaction: SkyraCommand.ChatInputInteraction) {
		const t = getSupportedUserLanguageT(interaction);
		const { options } = interaction;

		const before = options.getString('before');
		const after = options.getString('after');
		if (before && after) throw t(Root.PruneBeforeAndAfter);

		const target = before ?? after;
		const reference = target ? parseMessageReference(target) : { channelId: null, messageId: interaction.id };
		if (!reference) throw t(Root.PruneInvalidMessage);
		// An ID from another channel is still a valid position in this one, and would delete unrelated messages:
		if (reference.channelId && reference.channelId !== interaction.channelId) throw t(Root.PruneOtherChannel);

		const age = options.getString('age');
		const range = { minimum: 0, maximum: MaximumAge };
		const maximumAge = age
			? resolveTimeSpan(age, range)
					.mapErr((key) => t(key, { parameter: age, ...range }))
					.unwrapRaw()
			: MaximumAge;

		const user = options.getUser('user');
		const filter = options.getString('filter') as ContentFilter | null;
		const matches = this.createFilter({
			userIds: user ? [user.id] : [],
			maximumAge,
			filters: filter ? [filter] : [],
			pins: options.getBoolean('include-pins') ?? false,
			includes: options.getString('contains')
		});

		await interaction.deferReply({ flags: MessageFlags.Ephemeral });

		const channel = interaction.channel!;
		// Any ID is a valid position for Discord, even if it isn't a message's, and would delete unrelated messages:
		if (target && !(await resolveOnErrorCodes(channel.messages.fetch(reference.messageId), RESTJSONErrorCodes.UnknownMessage))) {
			throw t(Root.PruneMessageNotFound);
		}

		const limit = options.getInteger('amount', true);
		const position = after ? 'after' : 'before';
		const messages = await this.fetchMessages(channel, position, reference.messageId, matches);
		const count = await this.deleteMessages(channel, interaction.user.id, this.resolveKeys([...messages.keys()], position, limit));
		return interaction.editReply({ content: t(Root.PruneAlert, { count, total: limit }) });
	}

	private get timespan(): Argument<number> {
		return this.container.stores.get('arguments').get('timespan') as Argument<number>;
	}

	public override async messageRun(message: GuildMessage, args: SkyraCommand.Args) {
		const limit = await args.pick('integer', { minimum: 1, maximum: 100 });
		const filter = await this.getFilters(args);
		const rawPosition = args.finished ? null : await args.pick(UserCommand.position);
		const targetMessage = args.finished && rawPosition === null ? message : await args.pick('message');

		const position = this.resolvePosition(rawPosition);

		const filtered = await this.fetchMessages(message.channel, position, targetMessage.id, filter);

		const silent = args.getFlags(...silentFlags);
		if (silent && filtered.size !== 100) {
			filtered.set(message.id, message);
		}

		const count = await this.deleteMessages(message.channel, message.author.id, this.resolveKeys([...filtered.keys()], position, limit));
		if (silent) return null;

		const content = args.t(Root.PruneAlert, { count, total: limit });
		return sendTemporaryMessage(message, content, seconds(10));
	}

	private async fetchMessages(
		channel: GuildTextBasedChannel,
		position: 'before' | 'after',
		targetId: Snowflake,
		filter: BooleanFn<[GuildMessage]>
	) {
		const messages = (await channel.messages.fetch({ limit: 100, [position]: targetId })) as Collection<string, GuildMessage>;
		const filtered = messages.filter(filter);
		if (filtered.size === 0) this.error(Root.PruneNoDeletes);
		return filtered;
	}

	private async deleteMessages(channel: GuildTextBasedChannel, userId: Snowflake, ids: readonly Snowflake[]) {
		const logger = getLogger(channel.guild);

		// Perform a bulk delete, throw if it returns unknown message.
		logger.prune.set(channel.id, { userId });
		await channel.bulkDelete(ids).catch((error) => {
			logger.prune.unset(channel.id);
			if (error.code !== RESTJSONErrorCodes.UnknownMessage) throw error;
		});
		return ids.length;
	}

	private resolveKeys(messages: readonly string[], position: 'before' | 'after', limit: number) {
		return position === 'before' ? messages.slice(0, limit) : messages.slice(-limit);
	}

	private async getFilters(args: SkyraCommand.Args) {
		const user = args.finished ? null : await args.pick('user').catch(() => null);
		const userIds = user ? [user.id] : [];
		if (args.getFlags(...authorFlags)) userIds.push(args.message.author.id);

		const filters: ContentFilter[] = [];
		if (args.getFlags(...attachmentsFlags)) filters.push('attachments');
		else if (args.getFlags(...imageFlags)) filters.push('images');
		if (args.getFlags(...botsFlags)) filters.push('bots');
		if (args.getFlags(...humansFlags)) filters.push('humans');
		if (args.getFlags(...invitesFlags)) filters.push('invites');
		if (args.getFlags(...linksFlags)) filters.push('links');
		if (args.getFlags(...youFlags)) filters.push('skyra');

		return this.createFilter({
			userIds,
			maximumAge: await this.getAge(args),
			filters,
			pins: args.getFlags(...pinsFlags),
			includes: args.getOption(...includesOptions)
		});
	}

	private createFilter(options: FilterOptions) {
		const oldestMessageTimestamp = Date.now() - options.maximumAge;
		const fns: BooleanFn<[GuildMessage]>[] = [
			// Sanity check, only filter those that can be deleted:
			(message) => message.deletable,
			(message) => message.createdTimestamp > oldestMessageTimestamp,
			...options.userIds.map((id) => (message: GuildMessage) => message.author.id === id),
			...options.filters.map((filter) => UserCommand.contentFilters[filter])
		];

		if (!options.pins) fns.push((message) => !message.pinned);

		const includes = options.includes?.toLowerCase();
		if (!isNullishOrEmpty(includes)) fns.push((message) => message.content.toLowerCase().includes(includes));

		return andMix(...fns);
	}

	private resolvePosition(position: Position | null) {
		return position === Position.After ? 'after' : 'before';
	}

	private async getAge(args: SkyraCommand.Args) {
		const parameter = args.getOption(...ageOptions);
		if (parameter === null) return MaximumAge;

		const argument = this.timespan;
		const result = await argument.run(parameter, {
			args,
			argument,
			command: this,
			commandContext: args.commandContext,
			message: args.message,
			minimum: 0,
			maximum: MaximumAge
		});
		return result.unwrapRaw();
	}

	private static position = Args.make<Position>((parameter, { argument }) => {
		const position = UserCommand.kCommandPrunePositions[parameter.toLowerCase()];
		if (typeof position === 'undefined') {
			return Args.error({ parameter, argument, identifier: LanguageKeys.Commands.Moderation.PruneInvalidPosition });
		}

		return Args.ok(position);
	});

	private static readonly kInviteRegExp = /(?:discord\.(?:gg|io|me|plus|link)|invite\.(?:gg|ink)|discord(?:app)?\.com\/invite)\/(?:[\w-]{2,})/i;
	private static readonly kLinkRegExp = new RegExp(urlRegex({ requireProtocol: true, tlds: true }).source, 'i');
	private static readonly contentFilters: Record<ContentFilter, BooleanFn<[GuildMessage]>> = {
		attachments: (message) => message.attachments.size > 0,
		images: (message) => message.attachments.some((attachment) => !isNullish(getImageUrl(attachment.url))),
		bots: (message) => message.author.bot,
		humans: (message) => !message.author.bot,
		invites: (message) => UserCommand.kInviteRegExp.test(message.content),
		links: (message) => UserCommand.kLinkRegExp.test(message.content),
		skyra: (message) => message.author.id === process.env.CLIENT_ID
	};

	private static readonly kCommandPrunePositions: Record<string, Position> = {
		before: Position.Before,
		b: Position.Before,
		after: Position.After,
		a: Position.After
	};
}

interface FilterOptions {
	userIds: readonly Snowflake[];
	maximumAge: number;
	filters: readonly ContentFilter[];
	pins: boolean;
	includes: string | null;
}
