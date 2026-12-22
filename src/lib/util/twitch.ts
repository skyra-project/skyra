import { Result } from '@sapphire/framework';
import { RateLimitManager } from '@sapphire/ratelimits';
import { Time } from '@sapphire/time-utilities';
import { TwitchEventSubTypes } from '@skyra/twitch-helpers';

const manager = new RateLimitManager(Time.Minute * 10, 1);

/**
 * Registers a notification that is about to be sent.
 * @returns Whether to skip it, because the channel had the same one in the last 10 minutes.
 */
export function streamNotificationDrip(streamerId: string, channelId: string, type: TwitchEventSubTypes) {
	const id = `${streamerId}-${channelId}`;
	const skipped = Result.from(() => manager.acquire(`${id}-${type}`).consume()).isErr();

	// After an offline notification, the channel has to know if the stream comes back
	if (!skipped && type === TwitchEventSubTypes.StreamOffline) manager.delete(`${id}-${TwitchEventSubTypes.StreamOnline}`);
	return skipped;
}
