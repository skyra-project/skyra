import { isMainClient } from '#utils/functions';
import { ApplyOptions } from '@sapphire/decorators';
import { Events, Listener } from '@sapphire/framework';

@ApplyOptions<Listener.Options>({ event: Events.ShardReady })
export class UserListener extends Listener {
	public async run(shardId: number) {
		if (!isMainClient()) return;

		// `guildCreate` is not emitted for the guilds that invited Skyra back while the shard was disconnected. Skip the
		// unavailable ones, as it is not certain that she is in them:
		const guilds = this.container.client.guilds.cache.filter((guild) => guild.shardId === shardId && guild.available);
		await this.container.prisma.guildRemoval.deleteMany({ where: { guildId: { in: [...guilds.keys()] } } });
	}
}
