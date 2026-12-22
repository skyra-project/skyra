import { Result } from '@sapphire/framework';
import { RateLimitManager } from '@sapphire/ratelimits';
import { Time } from '@sapphire/time-utilities';

const manager = new RateLimitManager(Time.Minute * 10, 1);

/**
 * Registers a notification.
 * @returns Whether to skip it, because there was another with the same ID in the last 10 minutes.
 */
export function streamNotificationDrip(id: string) {
	return Result.from(() => manager.acquire(id).consume()).isErr();
}
