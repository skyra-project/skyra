import { endDeletedLockdowns } from '#lib/moderation';
import { ApplyOptions } from '@sapphire/decorators';
import { Events, Listener } from '@sapphire/framework';
import type { DMChannel, GuildBasedChannel } from 'discord.js';

@ApplyOptions<Listener.Options>({ event: Events.ChannelDelete })
export class UserListener extends Listener<typeof Events.ChannelDelete> {
	public run(channel: DMChannel | GuildBasedChannel) {
		return endDeletedLockdowns('channelId', channel.id);
	}
}
