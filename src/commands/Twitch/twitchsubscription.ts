import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedLanguageT, getSupportedUserLanguageT } from '#lib/i18n/translate';
import { SkyraSubcommand } from '#lib/structures';
import { PermissionLevels, type GuildMessage } from '#lib/types';
import { minutes } from '#utils/common';
import { BrandingColors } from '#utils/constants';
import { extractDetailedMentions, getColor, getFullEmbedAuthor, sendLoadingMessage } from '#utils/util';
import { channelMention } from '@discordjs/builders';
import type { GuildSubscription, TwitchSubscription, TwitchSubscriptionType } from '@prisma/client';
import { ApplyOptions, RequiresClientPermissions } from '@sapphire/decorators';
import { PaginatedMessage } from '@sapphire/discord.js-utilities';
import { Args, CommandOptionsRunTypeEnum, type ApplicationCommandRegistry } from '@sapphire/framework';
import { send } from '@sapphire/plugin-editable-commands';
import { applyLocalizedBuilder, createLocalizedChoice, type TFunction } from '@sapphire/plugin-i18next';
import { chunk, isNullish, isNullishOrEmpty } from '@sapphire/utilities';
import { envIsDefined } from '@skyra/env-utilities';
import {
	addEventSubscription,
	fetchUsers,
	removeEventSubscription,
	TwitchEventSubTypes,
	type TwitchHelixUsersSearchResult
} from '@skyra/twitch-helpers';
import {
	ChannelType,
	EmbedBuilder,
	InteractionContextType,
	MessageFlags,
	PermissionFlagsBits,
	type Guild,
	type GuildBasedChannel,
	type GuildChannel,
	type SlashCommandChannelOption,
	type SlashCommandStringOption,
	type ThreadChannel,
	type User
} from 'discord.js';

const Root = LanguageKeys.Commands.Twitch;

@ApplyOptions<SkyraSubcommand.Options>({
	enabled: envIsDefined('TWITCH_CLIENT_ID', 'TWITCH_CLIENT_SECRET', 'TWITCH_EVENT_SUB_SECRET', 'TWITCH_EVENT_SUB_CALLBACK'),
	aliases: ['twitch-subscription', 't-subscription', 't-sub'],
	description: LanguageKeys.Commands.Twitch.TwitchSubscriptionDescription,
	detailedDescription: LanguageKeys.Commands.Twitch.TwitchSubscriptionExtended,
	permissionLevel: PermissionLevels.Administrator,
	requiredClientPermissions: [PermissionFlagsBits.EmbedLinks],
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
		const streamer = (option: SlashCommandStringOption) => applyLocalizedBuilder(option, Root.OptionsTwitchStreamer).setMaxLength(25);
		const requiredStreamer = (option: SlashCommandStringOption) => streamer(option).setRequired(true);
		// The message command accepted any channel, so any must be removable:
		const anyChannel = (option: SlashCommandChannelOption) => applyLocalizedBuilder(option, Root.OptionsTwitchChannel).setRequired(true);
		const channel = (option: SlashCommandChannelOption) =>
			anyChannel(option).addChannelTypes(ChannelType.GuildText, ChannelType.GuildAnnouncement);
		const status = (option: SlashCommandStringOption) =>
			applyLocalizedBuilder(option, Root.OptionsTwitchStatus)
				.addChoices(
					createLocalizedChoice(Root.TwitchStatusOnline, { value: 'StreamOnline' }),
					createLocalizedChoice(Root.TwitchStatusOffline, { value: 'StreamOffline' })
				)
				.setRequired(true);

		registry.registerChatInputCommand((builder) =>
			applyLocalizedBuilder(builder, Root.ChatInputTwitch)
				.setContexts(InteractionContextType.Guild)
				.setDefaultMemberPermissions(PermissionFlagsBits.ManageGuild)
				.addSubcommand((subcommand) =>
					applyLocalizedBuilder(subcommand, Root.ChatInputTwitchAdd)
						.addStringOption(requiredStreamer)
						.addChannelOption(channel)
						.addStringOption(status)
						.addStringOption((option) => applyLocalizedBuilder(option, Root.OptionsTwitchMessage).setMaxLength(200))
				)
				.addSubcommand((subcommand) =>
					applyLocalizedBuilder(subcommand, Root.ChatInputTwitchRemove)
						.addStringOption(requiredStreamer)
						.addChannelOption(anyChannel)
						.addStringOption(status)
				)
				.addSubcommand((subcommand) => applyLocalizedBuilder(subcommand, Root.ChatInputTwitchReset).addStringOption(streamer))
				.addSubcommand((subcommand) => applyLocalizedBuilder(subcommand, Root.ChatInputTwitchShow).addStringOption(streamer))
		);
	}

	public async chatInputAdd(interaction: SkyraSubcommand.Interaction) {
		await interaction.deferReply({ flags: MessageFlags.Ephemeral });
		const { streamer, channel, status } = await this.resolveOptions(interaction);
		const t = getSupportedUserLanguageT(interaction);
		const message = interaction.options.getString('message');
		await this.assertChannelPermissions(interaction, t, channel, message);

		const content = await this.addSubscription(interaction.guild, t, streamer!, channel, status, message);
		return interaction.editReply({ content });
	}

	public async chatInputRemove(interaction: SkyraSubcommand.Interaction) {
		await interaction.deferReply({ flags: MessageFlags.Ephemeral });
		const { streamer, channel, status } = await this.resolveOptions(interaction);
		const content = await this.removeGuildSubscription(interaction.guild, getSupportedUserLanguageT(interaction), streamer!, channel, status);
		return interaction.editReply({ content });
	}

	public async chatInputReset(interaction: SkyraSubcommand.Interaction) {
		await interaction.deferReply({ flags: MessageFlags.Ephemeral });
		const streamer = await this.resolveStreamer(interaction);
		return interaction.editReply({ content: await this.resetGuild(interaction.guild, getSupportedUserLanguageT(interaction), streamer) });
	}

	public async chatInputShow(interaction: SkyraSubcommand.Interaction) {
		await interaction.deferReply();
		const streamer = await this.resolveStreamer(interaction);
		const color = interaction.member.displayColor || BrandingColors.Primary;
		const display = await this.getDisplay(interaction.guild, getSupportedLanguageT(interaction), streamer, interaction.user, color);
		return display.run(interaction, interaction.user);
	}

	public async add(message: GuildMessage, args: SkyraSubcommand.Args) {
		const streamer = await args.pick(UserCommand.streamer);
		const channel = await args.pick('channelName');
		const subscriptionType = await args.pick(UserCommand.status);
		const customMessage = await args.rest('string', { maximum: 200 }).catch(() => null);

		return send(message, await this.addSubscription(message.guild, args.t, streamer, channel, subscriptionType, customMessage));
	}

	public async remove(message: GuildMessage, args: SkyraSubcommand.Args) {
		const streamer = await args.pick(UserCommand.streamer);
		const channel = await args.pick('channelName');
		const subscriptionType = await args.pick(UserCommand.status);
		return send(message, await this.removeGuildSubscription(message.guild, args.t, streamer, channel, subscriptionType));
	}

	public async reset(message: GuildMessage, args: SkyraSubcommand.Args) {
		const streamer = args.finished ? null : await args.pick(UserCommand.streamer);
		return send(message, await this.resetGuild(message.guild, args.t, streamer));
	}

	@RequiresClientPermissions(PermissionFlagsBits.EmbedLinks)
	public async show(message: GuildMessage, args: SkyraSubcommand.Args) {
		const streamer = args.finished ? null : await args.pick(UserCommand.streamer);
		const response = await sendLoadingMessage(message, args.t);
		const display = await this.getDisplay(message.guild, args.t, streamer, message.author, getColor(message));
		await display.run(response, message.author);
		return response;
	}

	private async addSubscription(
		guild: Guild,
		t: TFunction,
		streamer: TwitchHelixUsersSearchResult,
		channel: GuildChannel | ThreadChannel,
		subscriptionType: TwitchSubscriptionType,
		customMessage: string | null
	) {
		if (subscriptionType === 'StreamOffline' && isNullishOrEmpty(customMessage)) {
			this.error(LanguageKeys.Commands.Twitch.TwitchSubscriptionAddMessageForOfflineRequired);
		}

		const { prisma } = this.container;

		// Get a potential pre-existing subscription for this streamer and subscriptionType
		const streamerForType = await prisma.twitchSubscription.findFirst({
			where: { streamerId: streamer.id, subscriptionType }
		});
		const guildSubscriptionsForGuild = await prisma.guildSubscription.findMany({
			where: { guildId: guild.id, channelId: channel.id },
			include: { subscription: true }
		});

		// Check if there is already a subscription for the given streamer, subscription type, and channel:
		const alreadyHasEntry = guildSubscriptionsForGuild.some(
			(guildSubscription) =>
				guildSubscription.subscription.streamerId === streamer.id && guildSubscription.subscription.subscriptionType === subscriptionType
		);

		// If that is the case then throw an error
		if (alreadyHasEntry) {
			this.error(LanguageKeys.Commands.Twitch.TwitchSubscriptionAddDuplicated);
		}

		// Add a new entry to the "guildSubscriptionsForGuild" for streamer, subscription type, channel and message
		if (streamerForType) {
			await prisma.guildSubscription.create({
				data: {
					guildId: guild.id,
					channelId: channel.id,
					message: customMessage ?? undefined,
					subscriptionId: streamerForType.id
				},
				select: null
			});
		} else {
			// Subscribe to the streamer on the Twitch API, returning the ID of the subscription
			const subscription = await addEventSubscription(streamer.id, TwitchEventSubTypes[subscriptionType]);
			await prisma.guildSubscription.create({
				data: {
					guildId: guild.id,
					channelId: channel.id,
					message: customMessage ?? undefined,
					subscription: {
						create: {
							streamerId: streamer.id,
							subscriptionType,
							subscriptionId: subscription.id
						}
					}
				},
				select: null
			});
		}

		return t(
			subscriptionType === 'StreamOnline'
				? LanguageKeys.Commands.Twitch.TwitchSubscriptionAddSuccessLive
				: LanguageKeys.Commands.Twitch.TwitchSubscriptionAddSuccessOffline,
			{ name: streamer.display_name, channel: channel.toString() }
		);
	}

	private async removeGuildSubscription(
		guild: Guild,
		t: TFunction,
		streamer: TwitchHelixUsersSearchResult,
		channel: GuildChannel | ThreadChannel,
		subscriptionType: TwitchSubscriptionType
	) {
		const guildSubscriptions = await this.getGuildSubscriptions(guild);

		// Get all subscriptions for the provided streamer
		const streamers = guildSubscriptions.filter((guildSubscription) => guildSubscription.subscription.streamerId === streamer.id);

		// If there are no subscriptions for this streamer, throw

		if (!streamers.length) {
			this.error(LanguageKeys.Commands.Twitch.TwitchSubscriptionRemoveStreamerNotSubscribed, { streamer: streamer.display_name });
		}

		// Get all subscriptions for the specified streamer and status
		const statuses = streamers.filter((guildSubscription) => guildSubscription.subscription.subscriptionType === subscriptionType);

		// If there are no subscriptions for this status then throw
		if (!statuses.length) {
			const statuses = t(LanguageKeys.Commands.Twitch.TwitchSubscriptionShowStatus);

			this.error(LanguageKeys.Commands.Twitch.TwitchSubscriptionRemoveStreamerStatusNotMatch, {
				streamer: streamer.display_name,
				status: this.getSubscriptionStatus(subscriptionType, statuses)
			});
		}

		// Get all subscriptions for this streamer, status and channel
		const streamerWithStatusHasChannel = statuses.find((guildSubscription) => guildSubscription.channelId === channel.id);

		// If there are no subscriptions configured for this channel then throw
		if (!streamerWithStatusHasChannel) {
			this.error(LanguageKeys.Commands.Twitch.TwitchSubscriptionRemoveNotToProvidedChannel, { channel });
		}

		// Remove the guild subscription. We always have just 1 left here.
		await this.#deleteSubscription(streamerWithStatusHasChannel);

		// Remove the subscription from the twitch API (if needed)
		await this.removeSubscription(streamerWithStatusHasChannel.subscription.subscriptionId);

		return t(
			subscriptionType === 'StreamOnline'
				? LanguageKeys.Commands.Twitch.TwitchSubscriptionRemoveSuccessLive
				: LanguageKeys.Commands.Twitch.TwitchSubscriptionRemoveSuccessOffline,
			{ name: streamer.display_name, channel: channelMention(channel.id) }
		);
	}

	private async resetGuild(guild: Guild, t: TFunction, streamer: TwitchHelixUsersSearchResult | null) {
		const guildSubscriptions = await this.getGuildSubscriptions(guild);
		let count = 0;

		const removals: Promise<void>[] = [];

		// Loop over all guildSubscriptions and remove them
		for (const guildSubscription of guildSubscriptions) {
			// If the streamer is defined
			if (streamer) {
				// Then only remove if the streamerId matches
				if (guildSubscription.subscription.streamerId === streamer.id) {
					removals.push(this.#deleteSubscription(guildSubscription));
					count++;
				}
				// Otherwise always remove
			} else {
				removals.push(this.#deleteSubscription(guildSubscription));
				count++;
			}
		}

		// Remove GuildSubscriptionEntities
		await Promise.all(removals);

		// Reset twitch subscriptions
		await this.resetSubscriptions(streamer);

		return t(Root.TwitchSubscriptionResetSuccess, { count });
	}

	private async getDisplay(guild: Guild, t: TFunction, streamer: TwitchHelixUsersSearchResult | null, author: User, color: number) {
		// Fetch the content to show in the reply message
		const lines = isNullish(streamer) ? await this.showAll(guild, t) : await this.showSingle(guild, streamer, t);

		// Create the pages and the URD to display them.
		const display = new PaginatedMessage({
			template: new EmbedBuilder() //
				.setAuthor(getFullEmbedAuthor(author))
				.setColor(color)
		});

		display.setIdle(minutes(5));
		for (const page of chunk(lines, 10)) display.addPageEmbed((embed) => embed.setDescription(page.join('\n')));
		return display;
	}

	/**
	 * Ensures Skyra can post in the channel, and that the member could post the message themselves, as she will send it for
	 * them.
	 */
	private async assertChannelPermissions(
		interaction: SkyraSubcommand.Interaction,
		t: TFunction,
		channel: GuildBasedChannel,
		message: string | null
	) {
		const me = await interaction.guild.members.fetchMe();
		if (!channel.permissionsFor(me).has([PermissionFlagsBits.ViewChannel, PermissionFlagsBits.SendMessages, PermissionFlagsBits.EmbedLinks])) {
			throw t(Root.TwitchMissingClientPermissions, { channel: channelMention(channel.id) });
		}

		const permissions = channel.permissionsFor(interaction.member);
		if (!permissions.has([PermissionFlagsBits.ViewChannel, PermissionFlagsBits.SendMessages])) {
			throw t(Root.TwitchMissingChannelPermissions, { channel: channelMention(channel.id) });
		}

		if (permissions.has(PermissionFlagsBits.MentionEveryone)) return;

		const { parse, roles } = extractDetailedMentions(message);
		const mentionsRole = [...roles].some((id) => !interaction.guild.roles.cache.get(id)?.mentionable);
		if (parse.length > 0 || mentionsRole) throw t(Root.TwitchMissingMentionPermissions, { channel: channelMention(channel.id) });
	}

	private async resolveOptions(interaction: SkyraSubcommand.Interaction) {
		return {
			streamer: await this.resolveStreamer(interaction),
			channel: interaction.options.getChannel('channel', true),
			status: interaction.options.getString('status', true) as TwitchSubscriptionType
		};
	}

	private async resolveStreamer(interaction: SkyraSubcommand.Interaction) {
		const login = interaction.options.getString('streamer');
		if (isNullishOrEmpty(login)) return null;

		const streamer = await UserCommand.fetchStreamer(login);
		if (isNullish(streamer)) this.error(Root.TwitchSubscriptionStreamerNotFound);
		return streamer;
	}

	private async showSingle(guild: Guild, streamer: TwitchHelixUsersSearchResult, t: TFunction) {
		const guildSubscriptions = await this.getGuildSubscriptions(guild);

		const subscriptionsForStreamer = guildSubscriptions.filter((guildSubscription) => guildSubscription.subscription.streamerId === streamer.id);

		if (!subscriptionsForStreamer.length) {
			this.error(LanguageKeys.Commands.Twitch.TwitchSubscriptionShowStreamerNotSubscribed);
		}

		// Return the line this guild and streamer.
		const statuses = t(LanguageKeys.Commands.Twitch.TwitchSubscriptionShowStatus);
		const lines: string[] = [];

		for (const guildSubscription of subscriptionsForStreamer) {
			lines.push(
				`${streamer.display_name} - ${channelMention(guildSubscription.channelId)} → ${this.getSubscriptionStatus(
					guildSubscription.subscription.subscriptionType,
					statuses
				)}`
			);
		}

		return lines;
	}

	private async showAll(guild: Guild, t: TFunction) {
		const guildSubscriptions = await this.getGuildSubscriptions(guild);

		// Get all the streamer IDs for this guild, put into a Set to remove duplicates
		// (i.e. different channels, different subscription types)
		const streamerIds = new Set(guildSubscriptions.map((guildSubscription) => guildSubscription.subscription.streamerId));

		const profiles = (await fetchUsers({ ids: streamerIds })).unwrapRaw();
		const names = new Map<string, string>();
		for (const profile of profiles.data) names.set(profile.id, profile.display_name);

		// Print all entries for this guild.
		const statuses = t(LanguageKeys.Commands.Twitch.TwitchSubscriptionShowStatus);
		const lines: string[] = [];

		for (const guildSubscription of guildSubscriptions) {
			const name = names.get(guildSubscription.subscription.streamerId) ?? t(LanguageKeys.Commands.Twitch.TwitchSubscriptionShowUnknownUser);

			lines.push(
				`${name} - ${channelMention(guildSubscription.channelId)} → ${this.getSubscriptionStatus(
					guildSubscription.subscription.subscriptionType,
					statuses
				)}`
			);
		}

		return lines;
	}

	private async removeSubscription(subscriptionId: string) {
		// Get all subscriptions for the provided streamer and subscription type
		const subscription = await this.container.prisma.twitchSubscription.findFirst({
			where: { subscriptionId },
			include: { guildSubscription: true }
		});

		// If there are no subscriptions for that streamer and subscription type then return
		if (!subscription) return;

		if (subscription.guildSubscription.length === 0) {
			await Promise.all([
				removeEventSubscription(subscription.subscriptionId), //
				this.container.prisma.twitchSubscription.delete({ where: { id: subscription.id } })
			]);
		}
	}

	private async resetSubscriptions(streamer: TwitchHelixUsersSearchResult | null) {
		// Get all subscriptions
		const subscriptions = await this.container.prisma.twitchSubscription.findMany({
			...(!isNullish(streamer) && {
				where: { streamerId: streamer.id }
			}),
			include: { guildSubscription: true }
		});

		// If there are no subscriptions then return
		if (!subscriptions) return;

		// Loop over all subscriptions
		for (const subscription of subscriptions) {
			// If the subscription has no servers then remove it
			if (subscription.guildSubscription.length === 0) {
				await Promise.all([
					removeEventSubscription(subscription.subscriptionId), //
					this.container.prisma.twitchSubscription.delete({ where: { id: subscription.id } })
				]);
			}
		}
	}

	private async getGuildSubscriptions(guild: Guild): Promise<Subscription[]> {
		// Get all subscriptions for the current server and channel combination
		const guildSubscriptionForGuild = await this.container.prisma.guildSubscription.findMany({
			where: { guildId: guild.id },
			include: { subscription: true }
		});

		if (guildSubscriptionForGuild.length === 0) {
			this.error(LanguageKeys.Commands.Twitch.TwitchSubscriptionNoSubscriptions);
		}

		return guildSubscriptionForGuild;
	}

	private getSubscriptionStatus(subscriptionType: TwitchSubscriptionType, statuses: { live: string; offline: string }) {
		return subscriptionType === 'StreamOnline' ? statuses.live : statuses.offline;
	}

	async #deleteSubscription(subscription: Subscription) {
		await this.container.prisma.guildSubscription.delete({
			where: {
				guildId_channelId_subscriptionId: {
					guildId: subscription.guildId,
					channelId: subscription.channelId,
					subscriptionId: subscription.subscriptionId
				}
			},
			select: null
		});
	}

	private static readonly streamer = Args.make<TwitchHelixUsersSearchResult>(async (parameter, { argument }) => {
		const streamer = await UserCommand.fetchStreamer(parameter);
		return streamer ? Args.ok(streamer) : Args.error({ parameter, argument, identifier: Root.TwitchSubscriptionStreamerNotFound });
	});

	private static readonly status = Args.make<TwitchSubscriptionType>((parameter, { args, argument }) => {
		const index = args.t(LanguageKeys.Commands.Twitch.TwitchSubscriptionStatusValues).indexOf(parameter.toLowerCase());
		if (index === -1) return Args.error({ parameter, argument, identifier: LanguageKeys.Commands.Twitch.TwitchSubscriptionInvalidStatus });
		if (index === 0) return Args.ok('StreamOnline');
		return Args.ok('StreamOffline');
	});

	private static async fetchStreamer(login: string): Promise<TwitchHelixUsersSearchResult | null> {
		try {
			const { data } = (await fetchUsers({ logins: [login] })).unwrapRaw();
			return data.at(0) ?? null;
		} catch {
			return null;
		}
	}
}

type Subscription = GuildSubscription & { subscription: TwitchSubscription };
