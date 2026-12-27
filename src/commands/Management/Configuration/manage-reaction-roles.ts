import { readSettings, writeSettings, writeSettingsTransaction, type ReactionRole } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedUserLanguageT } from '#lib/i18n/translate';
import { SkyraSubcommand } from '#lib/structures';
import { PermissionLevels, type GuildMessage } from '#lib/types';
import { minutes } from '#utils/common';
import { BrandingColors } from '#utils/constants';
import { getEmojiId, getEmojiObject, getEmojiString, getEmojiTextFormat, resolveEmojiId } from '#utils/functions';
import { LongLivingReactionCollector } from '#utils/LongLivingReactionCollector';
import { assertMemberManageableRoles, assertMemberPermissions, resolveRoleOption } from '#utils/moderation-utilities';
import { parseMessageReference } from '#utils/resolvers';
import { getColor, sendLoadingMessage } from '#utils/util';
import { channelMention, hideLinkEmbed, hyperlink, roleMention } from '@discordjs/builders';
import { ApplyOptions, RequiresClientPermissions } from '@sapphire/decorators';
import { PaginatedMessage } from '@sapphire/discord.js-utilities';
import { CommandOptionsRunTypeEnum, type ApplicationCommandRegistry } from '@sapphire/framework';
import { send } from '@sapphire/plugin-editable-commands';
import { applyLocalizedBuilder, type TFunction } from '@sapphire/plugin-i18next';
import { chunk } from '@sapphire/utilities';
import {
	ChannelType,
	EmbedBuilder,
	InteractionContextType,
	MessageFlags,
	PermissionFlagsBits,
	type AutocompleteInteraction,
	type Guild,
	type GuildBasedChannel,
	type GuildMember,
	type GuildTextBasedChannel
} from 'discord.js';

const Root = LanguageKeys.Commands.Management;

@ApplyOptions<SkyraSubcommand.Options>({
	aliases: ['mrr', 'managereactionrole', 'managerolereaction', 'managerolereactions'],
	description: LanguageKeys.Commands.Management.ManageReactionRolesDescription,
	detailedDescription: LanguageKeys.Commands.Management.ManageReactionRolesExtended,
	permissionLevel: PermissionLevels.Administrator,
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
		registry.registerChatInputCommand((builder) =>
			applyLocalizedBuilder(builder, Root.ChatInputReactionRoles)
				.setContexts(InteractionContextType.Guild)
				.setDefaultMemberPermissions(PermissionFlagsBits.ManageGuild | PermissionFlagsBits.ManageRoles)
				.addSubcommand((subcommand) =>
					applyLocalizedBuilder(subcommand, Root.ChatInputReactionRolesAdd)
						.addRoleOption((option) => applyLocalizedBuilder(option, Root.OptionsReactionRolesRole).setRequired(true))
						.addStringOption((option) => applyLocalizedBuilder(option, Root.OptionsReactionRolesEmoji).setRequired(true))
						.addStringOption((option) => applyLocalizedBuilder(option, Root.OptionsReactionRolesMessage))
						.addChannelOption((option) =>
							applyLocalizedBuilder(option, Root.OptionsReactionRolesChannel) //
								.addChannelTypes(ChannelType.GuildText, ChannelType.GuildAnnouncement)
						)
				)
				.addSubcommand((subcommand) =>
					applyLocalizedBuilder(subcommand, Root.ChatInputReactionRolesRemove).addStringOption((option) =>
						applyLocalizedBuilder(option, Root.OptionsReactionRolesEntry).setRequired(true).setAutocomplete(true)
					)
				)
				.addSubcommand((subcommand) => applyLocalizedBuilder(subcommand, Root.ChatInputReactionRolesReset))
				.addSubcommand((subcommand) => applyLocalizedBuilder(subcommand, Root.ChatInputReactionRolesShow))
		);
	}

	public override async autocompleteRun(interaction: AutocompleteInteraction<'cached'>) {
		const query = interaction.options.getFocused().trim().toLowerCase();
		const { reactionRoles } = await readSettings(interaction.guild);
		const choices = reactionRoles
			.map((entry) => ({ name: this.formatChoice(entry, interaction.member).slice(0, 100), value: this.getEntryId(entry) }))
			.filter(({ name, value }) => value.length <= 100 && name.toLowerCase().includes(query));
		return interaction.respond(choices.slice(0, 25));
	}

	public async chatInputAdd(interaction: SkyraSubcommand.Interaction) {
		assertMemberPermissions(interaction, PermissionFlagsBits.ManageRoles);
		const t = getSupportedUserLanguageT(interaction);
		const me = await interaction.guild.members.fetchMe();
		if (!me.permissions.has(PermissionFlagsBits.ManageRoles)) {
			throw t(LanguageKeys.Preconditions.ClientPermissions, { missing: ['ManageRoles'] });
		}

		const role = await resolveRoleOption(interaction);
		const emoji = getEmojiObject(interaction.options.getString('emoji', true).trim());
		if (!emoji) throw t(Root.ReactionRolesInvalidEmoji);

		await interaction.deferReply({ flags: MessageFlags.Ephemeral });
		const target = await this.resolveTarget(interaction, t);
		const reactionRole: ReactionRole = { emoji: getEmojiString(emoji), ...target, role: role.id };
		return interaction.editReply({ content: await this.addEntry(interaction.guild, t, reactionRole) });
	}

	public async chatInputRemove(interaction: SkyraSubcommand.Interaction) {
		const id = interaction.options.getString('reaction-role', true);
		const t = getSupportedUserLanguageT(interaction);
		const content = await this.removeEntry(
			interaction.guild,
			t,
			(entry) => this.getEntryId(entry) === id,
			(entry) => assertMemberManageableRoles(interaction, [entry.role])
		);
		return this.reply(interaction, content);
	}

	public async chatInputReset(interaction: SkyraSubcommand.Interaction) {
		await writeSettings(interaction.guild, ({ reactionRoles }) => {
			const roleIds = reactionRoles.map((entry) => entry.role);
			assertMemberManageableRoles(interaction, roleIds);
			return { reactionRoles: [] };
		});
		return this.reply(interaction, getSupportedUserLanguageT(interaction)(Root.ManageReactionRolesReset));
	}

	public async chatInputShow(interaction: SkyraSubcommand.Interaction) {
		const display = await this.getDisplay(interaction.guild, interaction.member.displayColor || BrandingColors.Primary);
		await interaction.deferReply();
		return display.run(interaction, interaction.user);
	}

	public async add(message: GuildMessage, args: SkyraSubcommand.Args) {
		const role = await args.pick('roleName');
		if (!args.finished) {
			const channel = await args.pick('textChannelName');
			const emoji = await args.pick('emoji');
			const reactionRole: ReactionRole = {
				emoji: getEmojiString(emoji),
				message: null,
				channel: channel.id,
				role: role.id
			};

			return send(message, await this.addEntry(message.guild, args.t, reactionRole));
		}

		await send(message, args.t(LanguageKeys.Commands.Management.ManageReactionRolesAddPrompt));

		const reaction = await LongLivingReactionCollector.collectOne({
			filter: (reaction) => reaction.userId === message.author.id && reaction.guild.id === message.guild.id
		});

		if (!reaction) this.error(LanguageKeys.Commands.Management.ManageReactionRolesAddMissing);

		const reactionRole: ReactionRole = {
			emoji: getEmojiString(reaction.emoji),
			message: reaction.messageId,
			channel: reaction.channel.id,
			role: role.id
		};
		return send(message, await this.addEntry(message.guild, args.t, reactionRole));
	}

	public async remove(message: GuildMessage, args: SkyraSubcommand.Args) {
		const role = await args.pick('roleName');
		const messageId = await args.pick('snowflake');
		const content = await this.removeEntry(
			message.guild,
			args.t,
			(entry) => (entry.message ?? entry.channel) === messageId && entry.role === role.id
		);
		return send(message, content);
	}

	public async reset(message: GuildMessage, args: SkyraSubcommand.Args) {
		await writeSettings(message.guild, { reactionRoles: [] });
		const content = args.t(LanguageKeys.Commands.Management.ManageReactionRolesReset);
		return send(message, content);
	}

	@RequiresClientPermissions(PermissionFlagsBits.EmbedLinks)
	public async show(message: GuildMessage, args: SkyraSubcommand.Args) {
		const display = await this.getDisplay(message.guild, getColor(message));
		const response = await sendLoadingMessage(message, args.t);
		await display.run(response, message.author);
		return response;
	}

	private reply(interaction: SkyraSubcommand.Interaction, content: string) {
		return interaction.reply({ content, flags: MessageFlags.Ephemeral });
	}

	private async resolveTarget(interaction: SkyraSubcommand.Interaction, t: TFunction): Promise<Pick<ReactionRole, 'channel' | 'message'>> {
		const parameter = interaction.options.getString('message');
		const selected = interaction.options.getChannel('channel');
		if (!parameter) {
			if (!selected) throw t(Root.ReactionRolesNoTarget);
			const members = [interaction.member, await interaction.guild.members.fetchMe()];
			if (!members.every((member) => selected.permissionsFor(member).has(PermissionFlagsBits.ViewChannel))) {
				throw t(Root.ReactionRolesMissingPermissions, { channel: channelMention(selected.id) });
			}
			return { channel: selected.id, message: null };
		}

		const reference = parseMessageReference(parameter);
		if (!reference) throw t(Root.ReactionRolesInvalidMessage);

		const channel = interaction.guild.channels.cache.get(reference.channelId ?? selected?.id ?? interaction.channelId);
		// The member must be able to read the message too:
		if (!channel?.isTextBased() || !(await this.canRead(channel, interaction.member))) throw t(Root.ReactionRolesInvalidMessage);

		const message = await channel.messages.fetch(reference.messageId).catch(() => null);
		if (!message) throw t(Root.ReactionRolesInvalidMessage);
		return { channel: channel.id, message: message.id };
	}

	private async canRead(channel: GuildTextBasedChannel, member: GuildMember) {
		const permissions = channel.permissionsFor(member);
		if (!permissions?.has([PermissionFlagsBits.ViewChannel, PermissionFlagsBits.ReadMessageHistory])) return false;
		if (channel.type !== ChannelType.PrivateThread || permissions.has(PermissionFlagsBits.ManageThreads)) return true;
		return (await channel.members.fetch(member.id).catch(() => null)) !== null;
	}

	private canSee(channel: GuildBasedChannel, member: GuildMember) {
		const permissions = channel.permissionsFor(member);
		if (!permissions?.has(PermissionFlagsBits.ViewChannel)) return false;
		if (channel.type !== ChannelType.PrivateThread || permissions.has(PermissionFlagsBits.ManageThreads)) return true;
		return channel.members.cache.has(member.id);
	}

	private async addEntry(guild: Guild, t: TFunction, entry: ReactionRole) {
		await writeSettings(guild, ({ reactionRoles }) => {
			// Only the first entry for a reaction is ever used in a message, or in a channel:
			const emojiId = resolveEmojiId(entry.emoji);
			const duplicated = reactionRoles.some(
				({ channel, emoji, message }) => channel === entry.channel && message === entry.message && resolveEmojiId(emoji) === emojiId
			);
			if (duplicated) this.error(Root.ReactionRolesDuplicated);

			return { reactionRoles: reactionRoles.concat(entry) };
		});

		const emoji = getEmojiTextFormat(entry.emoji);
		return entry.message
			? t(Root.ManageReactionRolesAdd, { emoji, url: this.getUrl(entry, guild) })
			: t(Root.ManageReactionRolesAddChannel, { emoji, channel: channelMention(entry.channel) });
	}

	private async removeEntry(guild: Guild, t: TFunction, predicate: (entry: ReactionRole) => boolean, assert?: (entry: ReactionRole) => void) {
		using trx = await writeSettingsTransaction(guild);
		const entry = trx.settings.reactionRoles.find(predicate);
		if (!entry) this.error(Root.ManageReactionRolesRemoveNotExists);
		assert?.(entry);

		// The same reaction role may have been added more than once:
		const emojiId = resolveEmojiId(entry.emoji);
		const isSame = ({ channel, emoji, message, role }: ReactionRole) =>
			channel === entry.channel && message === entry.message && role === entry.role && resolveEmojiId(emoji) === emojiId;
		await trx.write({ reactionRoles: trx.settings.reactionRoles.filter((other) => !isSame(other)) }).submit();
		return t(Root.ManageReactionRolesRemove, { emoji: getEmojiTextFormat(entry.emoji), url: this.getUrl(entry, guild) });
	}

	private async getDisplay(guild: Guild, color: number) {
		const { reactionRoles } = await readSettings(guild);
		if (reactionRoles.length === 0) this.error(Root.ManageReactionRolesShowEmpty);

		const display = new PaginatedMessage({ template: new EmbedBuilder().setColor(color) });
		display.setIdle(minutes(5));
		for (const bulk of chunk(reactionRoles, 15)) {
			const serialized = bulk.map((value) => this.format(value, guild)).join('\n');
			display.addPageEmbed((embed) => embed.setDescription(serialized));
		}

		return display;
	}

	private getUrl(entry: ReactionRole, guild: Guild) {
		return entry.message ? `<https://discord.com/channels/${guild.id}/${entry.channel}/${entry.message}>` : channelMention(entry.channel);
	}

	private getEntryId(entry: ReactionRole) {
		// The emoji is decoded because choices are limited to 100 characters, and encoded ones can take most of them:
		return `${entry.message ?? entry.channel}.${entry.role}.${getEmojiTextFormat(entry.emoji)}`;
	}

	private formatChoice(entry: ReactionRole, member: GuildMember) {
		const { guild } = member;
		const custom = guild.client.emojis.cache.get(getEmojiId(entry.emoji));
		const emoji = custom ? `:${custom.name}:` : getEmojiTextFormat(entry.emoji);
		const role = guild.roles.cache.get(entry.role)?.name ?? entry.role;
		const channel = guild.channels.cache.get(entry.channel);
		const name = channel && this.canSee(channel, member) ? channel.name : entry.channel;
		return `${emoji} ${role} | #${name}${entry.message ? ` | ${entry.message}` : ''}`;
	}

	private format(entry: ReactionRole, guild: Guild): string {
		const emoji = getEmojiTextFormat(entry.emoji);
		const role = roleMention(entry.role);
		const url = entry.message
			? hyperlink('🔗', hideLinkEmbed(`https://discord.com/channels/${guild.id}/${entry.channel}/${entry.message}`))
			: channelMention(entry.channel);
		return `${emoji} | ${role} -> ${url}`;
	}
}
