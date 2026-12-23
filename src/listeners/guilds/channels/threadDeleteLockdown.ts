import { endDeletedLockdowns } from '#lib/moderation';
import { ApplyOptions } from '@sapphire/decorators';
import { Events, Listener } from '@sapphire/framework';
import type { ThreadChannel } from 'discord.js';

@ApplyOptions<Listener.Options>({ event: Events.ThreadDelete })
export class UserListener extends Listener<typeof Events.ThreadDelete> {
	public run(channel: ThreadChannel) {
		return endDeletedLockdowns('channelId', channel.id);
	}
}
