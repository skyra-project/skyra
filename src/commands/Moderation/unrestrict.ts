import { LanguageKeys } from '#lib/i18n/languageKeys';
import { ModerationGroupCommand } from '#lib/moderation';
import { ApplyOptions } from '@sapphire/decorators';
import { PermissionFlagsBits } from 'discord.js';

const Root = LanguageKeys.Commands.Moderation;

@ApplyOptions<ModerationGroupCommand.Options>({
	key: Root.ChatInputUnrestrict,
	defaultMemberPermissions: PermissionFlagsBits.ModerateMembers,
	entries: [
		{ name: 'attachment', key: Root.ChatInputUnrestrictAttachment, command: 'unrestrictattachment' },
		{ name: 'embed', key: Root.ChatInputUnrestrictEmbed, command: 'unrestrictembed' },
		{ name: 'emoji', key: Root.ChatInputUnrestrictEmoji, command: 'unrestrictemoji' },
		{ name: 'reaction', key: Root.ChatInputUnrestrictReaction, command: 'unrestrictreaction' },
		{ name: 'voice', key: Root.ChatInputUnrestrictVoice, command: 'unrestrictvoice' }
	]
})
export class UserCommand extends ModerationGroupCommand {}
