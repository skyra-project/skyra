import { streamNotificationDrip } from '#utils/twitch';
import { Time } from '@sapphire/time-utilities';
import { TwitchEventSubTypes } from '@skyra/twitch-helpers';

describe('streamNotificationDrip', () => {
	const { StreamOnline, StreamOffline } = TwitchEventSubTypes;

	beforeEach(() => void vi.useFakeTimers());
	afterEach(() => void vi.useRealTimers());

	test('GIVEN repeated notifications THEN only skips those within 10 minutes', () => {
		expect(streamNotificationDrip('a', '1', StreamOnline)).toBe(false);
		expect(streamNotificationDrip('a', '2', StreamOnline)).toBe(false);

		vi.advanceTimersByTime(Time.Minute * 9);
		expect(streamNotificationDrip('a', '1', StreamOnline)).toBe(true);

		vi.advanceTimersByTime(Time.Minute);
		expect(streamNotificationDrip('a', '1', StreamOnline)).toBe(false);
	});

	test('GIVEN a stream that keeps dropping THEN sends when it comes back only once', () => {
		const results = Array.from({ length: 4 }, () => [
			streamNotificationDrip('b', '1', StreamOnline),
			streamNotificationDrip('b', '1', StreamOffline)
		]);
		expect(results).toEqual([
			[false, false],
			[false, true],
			[true, true],
			[true, true]
		]);
	});
});
