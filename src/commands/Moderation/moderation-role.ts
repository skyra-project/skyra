import { LanguageKeys } from '#lib/i18n/languageKeys';
import { ModerationGroupCommand } from '#lib/moderation';
import { PermissionLevels } from '#lib/types';
import { ApplyOptions } from '@sapphire/decorators';
import { PermissionFlagsBits } from 'discord.js';

const Root = LanguageKeys.Commands.Moderation;

@ApplyOptions<ModerationGroupCommand.Options>({
	key: Root.ChatInputRole,
	defaultMemberPermissions: PermissionFlagsBits.ManageRoles,
	// Same as `addrole` and `removerole`:
	permissionLevel: PermissionLevels.Administrator,
	entries: [
		{ name: 'add', key: Root.ChatInputRoleAdd, command: 'addrole', requiredMemberPermissions: PermissionFlagsBits.ManageRoles },
		{ name: 'remove', key: Root.ChatInputRoleRemove, command: 'removerole', requiredMemberPermissions: PermissionFlagsBits.ManageRoles }
	]
})
// Named `moderation-role` because `role` is an alias of the `roles` message command:
export class UserCommand extends ModerationGroupCommand {}
