import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedLanguageT } from '#lib/i18n/translate';
import { SkyraCommand } from '#lib/structures';
import { PermissionLevels, type GuildMessage } from '#lib/types';
import { resolveOnErrorCodes } from '#utils/common';
import { BrandingColors } from '#utils/constants';
import { isGuildOwner } from '#utils/functions';
import { getColor, sendLoadingMessage } from '#utils/util';
import { EmbedBuilder } from '@discordjs/builders';
import { ApplyOptions } from '@sapphire/decorators';
import { CommandOptionsRunTypeEnum, type ApplicationCommandRegistry } from '@sapphire/framework';
import { send } from '@sapphire/plugin-editable-commands';
import { applyLocalizedBuilder, type TFunction } from '@sapphire/plugin-i18next';
import { codeBlock } from '@sapphire/utilities';
import { InteractionContextType, PermissionFlagsBits, RESTJSONErrorCodes, type Guild, type GuildMember } from 'discord.js';

const [kLowestNumberCode, kHighestNumberCode] = ['0'.charCodeAt(0), '9'.charCodeAt(0)];

/** The maximum length of the listed errors, leaving room for the code block in the field's 1024 characters. */
const MaximumErrorsLength = 1000;

@ApplyOptions<SkyraCommand.Options>({
	aliases: ['dh'],
	description: LanguageKeys.Commands.Moderation.DehoistDescription,
	detailedDescription: LanguageKeys.Commands.Moderation.DehoistExtended,
	permissionLevel: PermissionLevels.Moderator,
	requiredClientPermissions: [PermissionFlagsBits.ManageNicknames, PermissionFlagsBits.EmbedLinks],
	runIn: [CommandOptionsRunTypeEnum.GuildAny]
})
export class UserCommand extends SkyraCommand {
	private kLowestCode = 'A'.charCodeAt(0);

	public override registerApplicationCommands(registry: ApplicationCommandRegistry) {
		registry.registerChatInputCommand((builder) =>
			applyLocalizedBuilder(builder, LanguageKeys.Commands.Moderation.ChatInputDehoist)
				.setContexts(InteractionContextType.Guild)
				.setDefaultMemberPermissions(PermissionFlagsBits.ManageNicknames)
		);
	}

	public override async messageRun(message: GuildMessage, args: SkyraCommand.Args) {
		if (message.guild.members.cache.size !== message.guild.memberCount) {
			await sendLoadingMessage(message, args.t);
			await message.guild.members.fetch();
		}

		const embed = await this.#dehoist(message.member, args.t, getColor(message), (content) => send(message, content));
		return send(message, { embeds: [embed] });
	}

	public override async chatInputRun(interaction: SkyraCommand.ChatInputInteraction) {
		await interaction.deferReply();

		const { guild } = interaction;
		if (guild.members.cache.size !== guild.memberCount) await guild.members.fetch();

		const color = interaction.member.displayColor || BrandingColors.Primary;
		// The interaction expires after 15 minutes, the members left must be processed regardless:
		const embed = await this.#dehoist(interaction.member, getSupportedLanguageT(interaction), color, (content) =>
			interaction.editReply({ content }).catch(() => null)
		);
		return resolveOnErrorCodes(
			interaction.editReply({ content: null, embeds: [embed] }),
			RESTJSONErrorCodes.InvalidWebhookToken,
			RESTJSONErrorCodes.UnknownWebhook,
			RESTJSONErrorCodes.UnknownMessage
		);
	}

	private canManage(author: GuildMember, target: GuildMember) {
		return isGuildOwner(author) || author.roles.highest.comparePositionTo(target.roles.highest) > 0;
	}

	private shouldDeHoist(member: GuildMember) {
		const { displayName } = member;
		if (!displayName) return false;

		const char = displayName.codePointAt(0)!;

		// If it's lower than '0' or is higher than '9' and lower than 'A', then it's hoisting
		return char < this.kLowestCode && (char < kLowestNumberCode || char > kHighestNumberCode);
	}

	private prepareFinalEmbed(guild: Guild, color: number, t: TFunction, deHoistedMembers: number, erroredChanges: ErroredChange[]) {
		const embedLanguage = t(LanguageKeys.Commands.Moderation.DehoistEmbed, {
			dehoistedMemberCount: deHoistedMembers,
			dehoistedWithErrorsCount: deHoistedMembers - erroredChanges.length,
			errored: erroredChanges.length,
			users: guild.members.cache.size
		});
		const embed = new EmbedBuilder().setColor(color).setTitle(embedLanguage.title);

		let { description } = embedLanguage;
		if (deHoistedMembers <= 0) description = embedLanguage.descriptionNoone;
		if (deHoistedMembers > 1) description = embedLanguage.descriptionMultipleMembers;
		if (erroredChanges.length > 0) {
			description = erroredChanges.length > 1 ? embedLanguage.descriptionWithMultipleErrors : embedLanguage.descriptionWithError;
			const codeblock = codeBlock('js', this.formatErrors(erroredChanges));
			embed.addFields({ name: embedLanguage.fieldErrorTitle, value: codeblock });
		}

		return embed.setDescription(description);
	}

	private formatErrors(changes: readonly ErroredChange[]) {
		let output = '';
		for (const [index, { oldNick, newNick }] of changes.entries()) {
			const line = `${oldNick} => ${newNick}\n`;
			if (output.length + line.length > MaximumErrorsLength) return `${output}+${changes.length - index}`;
			output += line;
		}

		return output.trimEnd();
	}

	async #dehoist(author: GuildMember, t: TFunction, color: number, report: (content: string) => Promise<unknown>) {
		const { guild } = author;
		let counter = 0;
		const errored: ErroredChange[] = [];
		const hoistedMembers: GuildMember[] = [];
		for (const member of guild.members.cache.values()) {
			if (member.manageable && this.canManage(author, member) && this.shouldDeHoist(member)) hoistedMembers.push(member);
		}

		if (hoistedMembers.length > 0) {
			await report(t(LanguageKeys.Commands.Moderation.DehoistStarting, { count: hoistedMembers.length }));
		}

		for (let i = 0; i < hoistedMembers.length; i++) {
			const member = hoistedMembers[i];
			const { displayName } = member;

			const char = displayName.codePointAt(0)!;

			// Replace the first character of the offending user's with an UTF-16 character, bringing'em down, down, down.
			// The ternary cuts 2 characters if the 1st codepoint belongs in UTF-16
			const newNick = `🠷${displayName.slice(char <= 0xff ? 1 : 2)}`;
			try {
				await member.setNickname(newNick, 'Dehoisting');
			} catch {
				errored.push({ oldNick: displayName, newNick });
			}

			++counter;

			// update the counter every 10 dehoists
			if ((i + 1) % 10 === 0) {
				const deHoistPercentage = (i / hoistedMembers.length) * 100;
				const content = t(LanguageKeys.Commands.Moderation.DehoistProgress, { count: i + 1, percentage: Math.round(deHoistPercentage) });
				await report(content);
			}
		}

		// We're done!
		return this.prepareFinalEmbed(guild, color, t, counter, errored);
	}
}

interface ErroredChange {
	oldNick: string;
	newNick: string;
}
