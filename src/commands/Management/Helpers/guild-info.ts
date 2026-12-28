import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedLanguageT } from '#lib/i18n/translate';
import { SkyraCommand } from '#lib/structures';
import type { GuildMessage } from '#lib/types';
import { minutes, seconds } from '#utils/common';
import { BrandingColors, ZeroWidthSpace } from '#utils/constants';
import { getColor, getTag } from '#utils/util';
import { time, TimestampStyles } from '@discordjs/builders';
import { ApplyOptions } from '@sapphire/decorators';
import { isCategoryChannel, isNewsChannel, isStageChannel, isTextChannel, isVoiceChannel, PaginatedMessage } from '@sapphire/discord.js-utilities';
import { CommandOptionsRunTypeEnum, type ApplicationCommandRegistry } from '@sapphire/framework';
import { send } from '@sapphire/plugin-editable-commands';
import { applyLocalizedBuilder, type TFunction } from '@sapphire/plugin-i18next';
import { chunk } from '@sapphire/utilities';
import { EmbedBuilder, InteractionContextType, PermissionFlagsBits, type Guild, type Role } from 'discord.js';

const SORT = (x: Role, y: Role) => Number(y.position > x.position) || Number(x.position === y.position) - 1;
const roleMention = (role: Role): string => role.toString();
const roleLimit = 15;

const paginatedMessagePermissions = PermissionFlagsBits.AddReactions | PermissionFlagsBits.ManageMessages;

@ApplyOptions<SkyraCommand.Options>({
	aliases: ['server-info'],
	description: LanguageKeys.Commands.Management.GuildInfoDescription,
	detailedDescription: LanguageKeys.Commands.Management.GuildInfoExtended,
	requiredClientPermissions: [PermissionFlagsBits.EmbedLinks],
	runIn: [CommandOptionsRunTypeEnum.GuildAny]
})
export class UserCommand extends SkyraCommand {
	public override registerApplicationCommands(registry: ApplicationCommandRegistry) {
		registry.registerChatInputCommand((builder) =>
			applyLocalizedBuilder(builder, LanguageKeys.Commands.Management.ChatInputGuildInfo) //
				.setContexts(InteractionContextType.Guild)
		);
	}

	public override async messageRun(message: GuildMessage, args: SkyraCommand.Args) {
		const color = getColor(message);
		const roles = this.getRoles(message.guild);

		if (message.channel.permissionsFor(message.guild.members.me!)!.has(paginatedMessagePermissions)) {
			const display = await this.buildDisplay(args.t, message.guild, roles, color);
			return display.run(message);
		}

		const embed = await this.getSummary(args.t, message.guild, roles, color);
		return send(message, { embeds: [embed] });
	}

	public override async chatInputRun(interaction: SkyraCommand.ChatInputInteraction) {
		await interaction.deferReply();

		const { guild } = interaction;
		const color = interaction.member.displayColor || BrandingColors.Primary;
		const display = await this.buildDisplay(getSupportedLanguageT(interaction), guild, this.getRoles(guild), color);
		return display.run(interaction, interaction.user);
	}

	private async buildDisplay(t: TFunction, guild: Guild, roles: Role[], color: number): Promise<PaginatedMessage> {
		const display = new PaginatedMessage({
			template: new EmbedBuilder() //
				.setColor(color)
				.setThumbnail(guild.iconURL({ size: 256, extension: 'png' })!)
				.setTitle(`${guild.name} [${guild.id}]`)
		});

		display.setIdle(minutes(5));
		display.addPageEmbed(await this.getSummary(t, guild, roles, color));
		if (guild.icon) display.addPageEmbed(this.getIcon(t, guild, color));
		if (guild.banner) display.addPageEmbed(this.getBanner(t, guild, color));
		if (guild.splash) display.addPageEmbed(this.getSplash(t, guild, color));
		if (guild.discoverySplash) display.addPageEmbed(this.getDiscoverySplash(t, guild, color));

		if (roles.length > roleLimit) {
			for (const batch of chunk(roles, 20)) {
				if (batch.length <= 10) {
					display.addPageEmbed((embed) => embed.addFields({ name: ZeroWidthSpace, value: batch.map(roleMention).join('\n') }));
				} else {
					const left = batch.slice(0, 10);
					const right = batch.slice(10);
					display.addPageEmbed((embed) =>
						embed.addFields(
							{ name: ZeroWidthSpace, value: left.map(roleMention).join('\n'), inline: true },
							{ name: ZeroWidthSpace, value: right.map(roleMention).join('\n'), inline: true }
						)
					);
				}
			}
		}

		return display;
	}

	private async getSummary(t: TFunction, guild: Guild, roles: Role[], color: number): Promise<EmbedBuilder> {
		const serverInfoTitles = t(LanguageKeys.Commands.Management.GuildInfoTitles);
		const roleCount = guild.roles.cache.size - 1;
		return new EmbedBuilder()
			.setColor(color)
			.setThumbnail(guild.iconURL({ size: 256, extension: 'png' })!)
			.setTitle(`${guild.name} [${guild.id}]`)
			.addFields(
				{ name: t(LanguageKeys.Commands.Whois.RolesTitle, { count: roleCount }), value: this.getSummaryRoles(t, roles) },
				{ name: serverInfoTitles.MEMBERS, value: await this.getSummaryMembers(t, guild), inline: true },
				{ name: serverInfoTitles.CHANNELS, value: this.getSummaryChannels(t, guild), inline: true },
				{ name: serverInfoTitles.OTHER, value: this.getSummaryOther(t, guild) }
			);
	}

	private getBanner(t: TFunction, guild: Guild, color: number): EmbedBuilder {
		return this.getImage(t(LanguageKeys.Commands.Management.GuildInfoBanner), guild.bannerURL({ size: 4096, extension: 'png' })!, color);
	}

	private getIcon(t: TFunction, guild: Guild, color: number): EmbedBuilder {
		return this.getImage(t(LanguageKeys.Commands.Management.GuildInfoIcon), guild.iconURL({ size: 4096, extension: 'png' })!, color);
	}

	private getSplash(t: TFunction, guild: Guild, color: number): EmbedBuilder {
		return this.getImage(t(LanguageKeys.Commands.Management.GuildInfoSplash), guild.splashURL({ size: 4096, extension: 'png' })!, color);
	}

	private getDiscoverySplash(t: TFunction, guild: Guild, color: number): EmbedBuilder {
		return this.getImage(
			t(LanguageKeys.Commands.Management.GuildInfoDiscoverySplash),
			guild.discoverySplashURL({ size: 4096, extension: 'png' })!,
			color
		);
	}

	private getImage(description: string, url: string, color: number): EmbedBuilder {
		return new EmbedBuilder().setColor(color).setDescription(`${description} [→](${url})`).setImage(url).setThumbnail(null!);
	}

	private getRoles(guild: Guild): Role[] {
		const roles = [...guild.roles.cache.values()].sort(SORT);
		// Pop off the @everyone role
		roles.pop();

		return roles;
	}

	private getSummaryRoles(t: TFunction, roles: Role[]): string {
		if (roles.length <= roleLimit) return t(LanguageKeys.Globals.AndListValue, { value: roles.map(roleMention) });

		const mentions = roles
			.slice(0, roleLimit - 1)
			.map(roleMention)
			.concat(t(LanguageKeys.Commands.Tools.WhoisMemberRoleListAndMore, { count: roles.length - roleLimit - 1 }));
		return t(LanguageKeys.Globals.AndListValue, { value: mentions });
	}

	private async getSummaryMembers(t: TFunction, guild: Guild): Promise<string> {
		const owner = await this.container.client.users.fetch(guild.ownerId);

		return t(LanguageKeys.Commands.Management.GuildInfoMembers, {
			memberCount: guild.memberCount,
			ownerId: owner.id,
			ownerTag: getTag(owner)
		});
	}

	private getSummaryChannels(t: TFunction, guild: Guild): string {
		let tChannels = 0;
		let vChannels = 0;
		let cChannels = 0;
		for (const channel of guild.channels.cache.values()) {
			if (isTextChannel(channel) || isNewsChannel(channel)) tChannels++;
			else if (isVoiceChannel(channel) || isStageChannel(channel)) vChannels++;
			else if (isCategoryChannel(channel)) cChannels++;
		}

		return t(LanguageKeys.Commands.Management.GuildInfoChannels, {
			text: tChannels,
			voice: vChannels,
			categories: cChannels,
			afkChannelText: guild.afkChannelId
				? t(LanguageKeys.Commands.Management.GuildInfoChannelsAfkChannelText, {
						afkChannel: guild.afkChannelId,
						afkTime: guild.afkTimeout / 60
					})
				: `**${t(LanguageKeys.Globals.None)}**`
		});
	}

	private getSummaryOther(t: TFunction, guild: Guild): string {
		return t(LanguageKeys.Commands.Management.GuildInfoOther, {
			size: guild.roles.cache.size,
			createdAt: time(seconds.fromMilliseconds(guild.createdTimestamp), TimestampStyles.ShortDateTime),
			verificationLevel: guild.verificationLevel
		});
	}
}
