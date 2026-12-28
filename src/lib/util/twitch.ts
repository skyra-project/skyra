import { AsyncQueue } from '@sapphire/async-queue';
import type { GuildTextBasedChannelTypes } from '@sapphire/discord.js-utilities';
import { container } from '@sapphire/framework';
import { RateLimitManager } from '@sapphire/ratelimits';
import { Time } from '@sapphire/time-utilities';
import { TwitchEventSubTypes } from '@skyra/twitch-helpers';
import { DiscordAPIError, type MessageCreateOptions } from 'discord.js';

const manager = new RateLimitManager(Time.Minute * 10, 1);
const queues = new Map<string, AsyncQueue>();

/**
 * Sends a notification about a stream, unless the channel had the same one in the last 10 minutes. One that Discord
 * rejects does not count. The notifications of a stream wait for each other, as the limit depends on the one before.
 */
export async function sendStreamNotification(
	streamerId: string,
	channel: GuildTextBasedChannelTypes,
	type: TwitchEventSubTypes,
	options: MessageCreateOptions
) {
	const id = `${streamerId}-${channel.id}`;
	const queue = queues.get(id) ?? new AsyncQueue();
	queues.set(id, queue);

	await queue.wait();
	try {
		const limit = manager.acquire(`${id}-${type}`);
		if (limit.limited) return;

		await channel.send(options);
		limit.consume();

		// After an offline notification, the channel has to know if the stream comes back
		if (type === TwitchEventSubTypes.StreamOffline) manager.delete(`${id}-${TwitchEventSubTypes.StreamOnline}`);
	} catch (error) {
		// Only log the type and Discord's code, as the rest of the error can have the request or the stream's details.
		const code = error instanceof DiscordAPIError ? ` ${error.code}` : '';
		container.logger.error(`[TWITCH] Failed to announce a stream in channel ${channel.id}: ${(error as Error).constructor.name}${code}`);
	} finally {
		queue.shift();
		if (queue.remaining === 0) queues.delete(id);
	}
}
