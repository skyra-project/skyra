import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedUserLanguageT } from '#lib/i18n/translate';
import { SkyraCommand } from '#lib/structures';
import { PermissionLevels, type GuildMessage } from '#lib/types';
import { hours, seconds } from '#utils/common';
import { resolveTimeSpan } from '#utils/resolvers';
import { getTag } from '#utils/util';
import { ApplyOptions } from '@sapphire/decorators';
import { CommandOptionsRunTypeEnum, type ApplicationCommandRegistry } from '@sapphire/framework';
import { send } from '@sapphire/plugin-editable-commands';
import { Time } from '@sapphire/time-utilities';
import { applyLocalizedBuilder, type TFunction } from '@sapphire/plugin-i18next';
import { ChannelType, InteractionContextType, MessageFlags, PermissionFlagsBits, channelMention, type TextChannel } from 'discord.js';

const Root = LanguageKeys.Commands.Moderation;
const MAXIMUM_DURATION = hours(6);

@ApplyOptions<SkyraCommand.Options>({
	aliases: ['sm'],
	description: LanguageKeys.Commands.Moderation.SlowmodeDescription,
	detailedDescription: LanguageKeys.Commands.Moderation.SlowmodeExtended,
	permissionLevel: PermissionLevels.Moderator,
	// The slash command can change another channel, and checks its type:
	runIn: { messageRun: [CommandOptionsRunTypeEnum.GuildText], chatInputRun: [CommandOptionsRunTypeEnum.GuildAny] }
})
export class UserCommand extends SkyraCommand {
	public override registerApplicationCommands(registry: ApplicationCommandRegistry) {
		registry.registerChatInputCommand((builder) =>
			applyLocalizedBuilder(builder, Root.ChatInputSlowmode)
				.setContexts(InteractionContextType.Guild)
				.setDefaultMemberPermissions(PermissionFlagsBits.ManageChannels)
				.addStringOption((option) => applyLocalizedBuilder(option, Root.OptionsSlowmodeDuration).setMaxLength(50).setRequired(true))
				.addChannelOption((option) => applyLocalizedBuilder(option, Root.OptionsSlowmodeChannel).addChannelTypes(ChannelType.GuildText))
		);
	}

	public override async messageRun(message: GuildMessage, args: SkyraCommand.Args) {
		const duration = await args
			.pick('reset')
			.then(() => 0)
			.catch(() => args.rest('timespan', { minimum: 0, maximum: MAXIMUM_DURATION }));
		const cooldown = this.#roundCooldown(duration);

		const channel = message.channel as TextChannel;
		if (!channel.manageable) this.error(Root.SlowmodeNotManageable, { channel: channelMention(channel.id) });

		await channel.setRateLimitPerUser(seconds.fromMilliseconds(cooldown));

		const content =
			cooldown === 0
				? args.t(LanguageKeys.Commands.Moderation.SlowmodeReset)
				: args.t(LanguageKeys.Commands.Moderation.SlowmodeSet, { cooldown });

		return send(message, content);
	}

	public override async chatInputRun(interaction: SkyraCommand.ChatInputInteraction) {
		const t = getSupportedUserLanguageT(interaction);
		const channel = (interaction.options.getChannel('channel') ?? interaction.channel) as TextChannel | null;
		if (channel?.type !== ChannelType.GuildText) throw t(Root.SlowmodeInvalidChannel);

		// Discord only checks the command's permissions in the channel it was used in:
		const isRemote = channel.id !== interaction.channelId;
		if (isRemote && !channel.permissionsFor(interaction.member).has([PermissionFlagsBits.ViewChannel, PermissionFlagsBits.ManageChannels])) {
			throw t(Root.SlowmodeMissingPermissions, { channel: channelMention(channel.id) });
		}

		if (!channel.manageable) throw t(Root.SlowmodeNotManageable, { channel: channelMention(channel.id) });

		const cooldown = this.#resolveCooldown(t, interaction.options.getString('duration', true));

		// Discord can make the request wait for longer than the interaction lasts:
		await interaction.deferReply({ flags: MessageFlags.Ephemeral });
		await channel.setRateLimitPerUser(seconds.fromMilliseconds(cooldown), t(Root.SlowmodeAuditLog, { user: getTag(interaction.user) }));

		const context = { channel: channelMention(channel.id), cooldown };
		const content = cooldown === 0 ? t(Root.SlowmodeChannelReset, context) : t(Root.SlowmodeChannelSet, context);
		return interaction.editReply({ content });
	}

	#resolveCooldown(t: TFunction, parameter: string) {
		if (parameter.toLowerCase() === 'off') return 0;

		const duration = resolveTimeSpan(parameter, { minimum: 0, maximum: MAXIMUM_DURATION })
			.mapErr((key) => t(key, { parameter, minimum: 0, maximum: MAXIMUM_DURATION }))
			.unwrapRaw();
		return this.#roundCooldown(duration);
	}

	/** Discord takes seconds. Rounds up, so that a short duration does not turn slowmode off. */
	#roundCooldown(duration: number) {
		return seconds(Math.ceil(duration / Time.Second));
	}
}
