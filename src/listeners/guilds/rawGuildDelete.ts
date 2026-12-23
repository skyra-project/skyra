import { deleteSettingsCached } from '#lib/database';
import { isMainClient } from '#utils/functions';
import { ApplyOptions } from '@sapphire/decorators';
import { Listener } from '@sapphire/framework';
import { GatewayDispatchEvents, type GatewayGuildDeleteDispatchData } from 'discord.js';

@ApplyOptions<Listener.Options>({ event: GatewayDispatchEvents.GuildDelete, emitter: 'ws' })
export class UserListener extends Listener {
	public async run(data: GatewayGuildDeleteDispatchData) {
		if (data.unavailable) return;

		deleteSettingsCached(data.id);

		if (!isMainClient()) return;

		// The data is deleted 30 days later, see the `guildCleanup` task:
		const removedAt = new Date();
		await this.container.prisma.guildRemoval.upsert({
			where: { guildId: data.id },
			create: { guildId: data.id, removedAt },
			update: { removedAt }
		});
	}
}
