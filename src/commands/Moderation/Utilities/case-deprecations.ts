import { LanguageKeys } from '#lib/i18n/languageKeys';
import { SkyraCommand } from '#lib/structures';
import { PermissionLevels, type GuildMessage } from '#lib/types';
import { getMessageCommandRemovalDate } from '#utils/slash-commands';
import { ApplyOptions } from '@sapphire/decorators';
import { CommandOptionsRunTypeEnum } from '@sapphire/framework';
import { send } from '@sapphire/plugin-editable-commands';
import { chatInputApplicationCommandMention } from 'discord.js';

const Root = LanguageKeys.Commands.Shared;

/** Points the message commands that `/case` replaced to it, until message commands go away. */
@ApplyOptions<SkyraCommand.Options>({
	name: '\u200Bcase-deprecations',
	aliases: ['reason', 'unwarn', 'unwarning', 'uw', 'history', 'hd', 'ho'],
	description: Root.SlashOnlyErrorMessage,
	detailedDescription: Root.SlashOnlyDetailedDescription,
	hidden: true,
	permissionLevel: PermissionLevels.Moderator,
	runIn: [CommandOptionsRunTypeEnum.GuildAny]
})
export class UserCommand extends SkyraCommand {
	public override async messageRun(message: GuildMessage, args: SkyraCommand.Args, context: SkyraCommand.RunContext) {
		const caseCommand = this.store.get('case') as SkyraCommand;
		const subcommand = this.#getSubcommand(context.commandName);
		const command = chatInputApplicationCommandMention(caseCommand.name, subcommand, caseCommand.getGlobalCommandId());
		return send(message, args.t(Root.SwitchNotice, { command, date: getMessageCommandRemovalDate() }));
	}

	#getSubcommand(name: string) {
		switch (name) {
			case 'reason':
				return 'edit';
			case 'unwarn':
			case 'unwarning':
			case 'uw':
				return 'archive';
			default:
				return 'list';
		}
	}
}
