import { LanguageKeys } from '#lib/i18n/languageKeys';
import { ModerationGroupCommand } from '#lib/moderation';
import { ApplyOptions } from '@sapphire/decorators';
import { PermissionFlagsBits } from 'discord.js';

const Root = LanguageKeys.Commands.Moderation;

@ApplyOptions<ModerationGroupCommand.Options>({
	key: Root.ChatInputRestrict,
	defaultMemberPermissions: PermissionFlagsBits.ModerateMembers,
	entries: [
		{ name: 'attachment', key: Root.ChatInputRestrictAttachment, command: 'restrictattachment' },
		{ name: 'embed', key: Root.ChatInputRestrictEmbed, command: 'restrictembed' },
		{ name: 'emoji', key: Root.ChatInputRestrictEmoji, command: 'restrictemoji' },
		{ name: 'reaction', key: Root.ChatInputRestrictReaction, command: 'restrictreaction' },
		{ name: 'voice', key: Root.ChatInputRestrictVoice, command: 'restrictvoice' }
	]
})
export class UserCommand extends ModerationGroupCommand {}
