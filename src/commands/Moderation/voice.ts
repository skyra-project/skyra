import { LanguageKeys } from '#lib/i18n/languageKeys';
import { ModerationGroupCommand } from '#lib/moderation';
import { ApplyOptions } from '@sapphire/decorators';
import { PermissionFlagsBits } from 'discord.js';

const Root = LanguageKeys.Commands.Moderation;

@ApplyOptions<ModerationGroupCommand.Options>({
	key: Root.ChatInputVoice,
	defaultMemberPermissions: PermissionFlagsBits.MuteMembers,
	entries: [
		{ name: 'mute', key: Root.ChatInputVoiceMute, command: 'vmute', requiredMemberPermissions: PermissionFlagsBits.MuteMembers },
		{ name: 'unmute', key: Root.ChatInputVoiceUnmute, command: 'vunmute', requiredMemberPermissions: PermissionFlagsBits.MuteMembers },
		{ name: 'kick', key: Root.ChatInputVoiceKick, command: 'voicekick', requiredMemberPermissions: PermissionFlagsBits.MoveMembers }
	]
})
export class UserCommand extends ModerationGroupCommand {}
