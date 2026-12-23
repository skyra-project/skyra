import { endDeletedLockdowns } from '#lib/moderation';
import { ApplyOptions } from '@sapphire/decorators';
import { Events, Listener } from '@sapphire/framework';
import type { Role } from 'discord.js';

@ApplyOptions<Listener.Options>({ event: Events.GuildRoleDelete })
export class UserListener extends Listener<typeof Events.GuildRoleDelete> {
	public run(role: Role) {
		return endDeletedLockdowns('roleId', role.id);
	}
}
