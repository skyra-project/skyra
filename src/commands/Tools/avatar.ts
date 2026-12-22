import { LanguageKeys } from '#lib/i18n/languageKeys';
import { SkyraCommand } from '#lib/structures';
import { BrandingColors } from '#utils/constants';
import { getColor, getDisplayAvatar, getEmbedAuthor } from '#utils/util';
import { EmbedBuilder } from '@discordjs/builders';
import { ApplyOptions } from '@sapphire/decorators';
import type { ApplicationCommandRegistry } from '@sapphire/framework';
import { send } from '@sapphire/plugin-editable-commands';
import { applyLocalizedBuilder } from '@sapphire/plugin-i18next';
import { InteractionContextType, PermissionFlagsBits, type GuildMember, type ImageSize, type Message, type User } from 'discord.js';

const Root = LanguageKeys.Commands.Tools;

const VALID_SIZES = [16, 32, 64, 128, 256, 512, 1024, 2048, 4096] as const satisfies readonly ImageSize[];

@ApplyOptions<SkyraCommand.Options>({
	aliases: ['a', 'av', 'ava'],
	description: LanguageKeys.Commands.Tools.AvatarDescription,
	detailedDescription: LanguageKeys.Commands.Tools.AvatarExtended,
	options: ['size'],
	requiredClientPermissions: [PermissionFlagsBits.EmbedLinks]
})
export class UserCommand extends SkyraCommand {
	public override registerApplicationCommands(registry: ApplicationCommandRegistry) {
		registry.registerChatInputCommand((builder) =>
			applyLocalizedBuilder(builder, Root.ChatInputAvatar)
				.setContexts(InteractionContextType.Guild, InteractionContextType.BotDM)
				.addUserOption((option) => applyLocalizedBuilder(option, Root.OptionsAvatarUser))
				.addIntegerOption((option) =>
					applyLocalizedBuilder(option, Root.OptionsAvatarSize).addChoices(VALID_SIZES.map((size) => ({ name: `${size}px`, value: size })))
				)
		);
	}

	public override async messageRun(message: Message, args: SkyraCommand.Args) {
		const user = args.finished ? message.author : await args.pick('userName');
		const sizeFlag = args.getOption('size');
		const size = sizeFlag ? this.resolveSize(sizeFlag) : 2048;

		return send(message, { embeds: [this.#getEmbed(user, size, getColor(message))] });
	}

	public override async chatInputRun(interaction: SkyraCommand.ChatInputInteraction) {
		const user = interaction.options.getUser('user') ?? interaction.user;
		const size = (interaction.options.getInteger('size') ?? 2048) as ImageSize;
		// There is no member in DMs:
		const color = (interaction.member as GuildMember | null)?.displayColor || BrandingColors.Primary;
		return interaction.reply({ embeds: [this.#getEmbed(user, size, color)] });
	}

	private resolveSize(parameter: string): ImageSize {
		const size = Number(parameter) as ImageSize;
		if (Number.isNaN(size) || !VALID_SIZES.includes(size)) return 2048;
		return size;
	}

	#getEmbed(user: User, size: ImageSize, color: number) {
		if (!user.avatar) this.error(Root.AvatarNone);

		return new EmbedBuilder() //
			.setAuthor(getEmbedAuthor(user))
			.setColor(color)
			.setImage(getDisplayAvatar(user, { size }));
	}
}
