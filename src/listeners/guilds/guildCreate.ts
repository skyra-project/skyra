import { isMainClient } from '#utils/functions';
import { Listener } from '@sapphire/framework';
import type { Guild } from 'discord.js';

export class UserListener extends Listener {
	public async run(guild: Guild) {
		if (!isMainClient()) return;

		// Skyra was invited back, so keep the data:
		await this.container.prisma.guildRemoval.deleteMany({ where: { guildId: guild.id } });
	}
}
