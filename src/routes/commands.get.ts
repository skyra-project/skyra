import { ratelimit } from '#lib/api/utils';
import type { LanguageHelpDisplayOptions } from '#lib/i18n/LanguageHelp';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getT } from '#lib/i18n/translate';
import type { SkyraCommand } from '#lib/structures';
import { PermissionLevels } from '#lib/types';
import { seconds } from '#utils/common';
import { getChatInputCommandData, getChatInputCommandName, getDisplayPrefix } from '#utils/slash-commands';
import type { Command } from '@sapphire/framework';
import { Route } from '@sapphire/plugin-api';
import type { TFunction } from '@sapphire/plugin-i18next';
import type { APIApplicationCommandOption, ApplicationCommandOptionType, Locale, LocaleString } from 'discord.js';

/**
 * The commands whose help only describes the message command. `/mute` just points to `/timeout`, and `/reaction-roles`
 * takes a message instead of listening to reactions.
 */
const MessageOnlyHelp = new Set(['manage-reaction-roles', 'mute']);

/** The commands whose reminder explains the arguments of the message command. */
const MessageOnlyReminder = new Set(['roles', 'roleset', 'slowmode']);

export class UserRoute extends Route {
	@ratelimit(seconds(2), 2)
	public run(request: Route.Request, response: Route.Response) {
		const { lang, category } = request.query;
		const commands = this.container.stores.get('commands');
		const language = getT(lang as LocaleString);
		const filtered = (category ? commands.filter((cmd) => cmd.category === category) : commands).filter(
			// The names that start with a zero-width space only point to another command:
			(cmd) => (cmd as SkyraCommand).permissionLevel < PermissionLevels.BotOwner && !cmd.name.startsWith('\u200B')
		);

		return response.json(filtered.map(UserRoute.process.bind(null, language)));
	}

	private static process(t: TFunction, cmd: Command) {
		const command = cmd as SkyraCommand;
		const slashOnly = command.detailedDescription === LanguageKeys.Commands.Shared.SlashOnlyDetailedDescription;
		const data = getChatInputCommandData(command);
		const locale = t.lng as Locale;
		const help = slashOnly ? {} : t(command.detailedDescription, { prefix: getDisplayPrefix() });
		return {
			category: command.category,
			description: t(command.description),
			// Describes the message command, the slash command has its own fields:
			extendedHelp: help,
			guarded: command.guarded,
			// The settings refer to commands by this name, `slashName` is only for display:
			name: command.name,
			slashName: data?.name_localizations?.[locale] ?? data?.name ?? null,
			slashDescription: data?.description_localizations?.[locale] ?? data?.description ?? null,
			slashHelp: UserRoute.processSlashHelp(command, help),
			slashOptions: UserRoute.processOptions(locale, data?.options),
			slashPermissions: data?.default_member_permissions ?? null,
			permissionLevel: command.permissionLevel,
			preconditions: command.preconditions
		};
	}

	/** Gets the parts of the help that also apply to the slash command, which has no usages, flags or examples. */
	private static processSlashHelp(command: SkyraCommand, { extendedHelp, reminder }: LanguageHelpDisplayOptions) {
		if (getChatInputCommandName(command) === null || MessageOnlyHelp.has(command.name)) return {};
		return { extendedHelp, reminder: MessageOnlyReminder.has(command.name) ? undefined : reminder };
	}

	private static processOptions(locale: Locale, options: readonly APIApplicationCommandOption[] = []): SlashOption[] {
		return options.map((option) => ({
			type: option.type,
			name: option.name_localizations?.[locale] ?? option.name,
			description: option.description_localizations?.[locale] ?? option.description,
			required: option.required ?? false,
			choices: 'choices' in option ? option.choices?.map((choice) => choice.name_localizations?.[locale] ?? choice.name) : undefined,
			options: 'options' in option ? UserRoute.processOptions(locale, option.options) : undefined
		}));
	}
}

interface SlashOption {
	type: ApplicationCommandOptionType;
	name: string;
	description: string;
	required: boolean;
	/** The names of the values the option accepts, if limited. */
	choices?: string[];
	/** The options of the subcommand or subcommand group. */
	options?: SlashOption[];
}
