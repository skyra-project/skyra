import { CommandMatcher, Serializer, type PermissionsNode } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import type { SkyraCommand } from '#lib/structures';
import { PermissionLevels } from '#lib/types';
import type { CommandStore } from '@sapphire/framework';
import { isObject } from '@sapphire/utilities';
import type { GuildMember, Role } from 'discord.js';

export class UserSerializer extends Serializer<PermissionsNode> {
	public parse(_: Serializer.Args, { t }: Serializer.UpdateContext) {
		return this.error(t(LanguageKeys.Serializers.Unsupported));
	}

	public async isValid(value: PermissionsNode, { t, entity, entry, guild }: Serializer.UpdateContext): Promise<boolean> {
		// Safe-guard checks against arbitrary data
		if (!isObject(value)) throw t(LanguageKeys.Serializers.PermissionNodeInvalid);
		if (Object.keys(value).length !== 3) throw t(LanguageKeys.Serializers.PermissionNodeInvalid);
		if (typeof value.id !== 'string') throw t(LanguageKeys.Serializers.PermissionNodeInvalid);
		if (!Array.isArray(value.allow)) throw t(LanguageKeys.Serializers.PermissionNodeInvalid);
		if (!Array.isArray(value.deny)) throw t(LanguageKeys.Serializers.PermissionNodeInvalid);

		// Check for target validity
		let target: GuildMember | Role;
		if (entry.property === 'permissionsRoles') {
			const role = guild.roles.cache.get(value.id);
			if (!role) throw t(LanguageKeys.Serializers.PermissionNodeInvalidTarget);
			target = role;
		} else {
			target = await guild.members.fetch(value.id).catch(() => {
				throw t(LanguageKeys.Serializers.PermissionNodeInvalidTarget);
			});
		}

		// The @everyone role should not have allows
		if (target.id === guild.id && value.allow.length !== 0) {
			throw t(LanguageKeys.Serializers.PermissionNodeSecurityEveryoneAllows);
		}

		// The owner cannot have allows nor denies
		if (target.id === guild.ownerId) {
			throw t(LanguageKeys.Serializers.PermissionNodeSecurityOwner);
		}

		// Check all commands
		const commands = this.container.stores.get('commands');
		// The matches, and whether all the names for each of them were already saved in the same list:
		const checked = new Map<string, boolean>();

		// The saved commands may have been removed or never matched, they must not prevent others from being changed:
		const saved = (entity[entry.property] as readonly PermissionsNode[]).find((node) => node.id === value.id);
		const conf = commands.get('conf') as SkyraCommand;

		// Nodes with several names for the same command were accepted before, so only the new ones are rejected:
		const kept = { allow: saved?.allow.slice() ?? [], deny: saved?.deny.slice() ?? [] };
		const isKept = (type: 'allow' | 'deny', command: string) => {
			const index = kept[type].indexOf(command);
			return index !== -1 && kept[type].splice(index, 1).length === 1;
		};

		const entries = [
			...value.allow.map((command) => ({ command, unchanged: isKept('allow', command) })),
			...value.deny.map((command) => ({ command, unchanged: isKept('deny', command) }))
		];

		for (const { command, unchanged } of entries) {
			const isSaved = Boolean(saved?.allow.includes(command) || saved?.deny.includes(command));
			const match = CommandMatcher.resolve(command) ?? (isSaved ? command : null);
			// They are matched as they are saved, so names with a different case would do nothing:
			const matches = isSaved || CommandMatcher.matchesAnyCommand(command);
			if (match === null || !matches || !this.validCommand(commands, match)) {
				throw t(LanguageKeys.Serializers.PermissionNodeInvalidCommand, { command });
			}

			if (checked.has(match) && !(unchanged && checked.get(match))) {
				throw t(LanguageKeys.Serializers.PermissionNodeDuplicatedCommand, { command });
			}

			checked.set(match, unchanged);
		}

		// Denying `conf` to everyone would leave only the owner with access to the dashboard:
		const locksOut = value.deny.find((command) => !saved?.deny.includes(command) && CommandMatcher.match(command, conf));
		if (target.id === guild.id && locksOut !== undefined) {
			throw t(LanguageKeys.Serializers.PermissionNodeSecurityGuarded, { command: conf.name });
		}

		return true;
	}

	public override stringify(value: PermissionsNode) {
		return `${value.id}(${value.allow.join(', ')} | ${value.deny.join(', ')})`;
	}

	private validCommand(commands: CommandStore, name: string) {
		const command = commands.get(name) as SkyraCommand | undefined;

		// No command means it matched a group, which is fine:
		if (command === undefined) return true;

		// If it matched a command, it must not be a bot-owner one:
		return command.permissionLevel < PermissionLevels.BotOwner;
	}
}
