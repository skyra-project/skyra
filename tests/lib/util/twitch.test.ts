import { streamNotificationDrip } from '#utils/twitch';
import { Time } from '@sapphire/time-utilities';

describe('streamNotificationDrip', () => {
	beforeEach(() => void vi.useFakeTimers());
	afterEach(() => void vi.useRealTimers());

	test('GIVEN repeated notifications THEN only skips those within 10 minutes', () => {
		expect(streamNotificationDrip('a')).toBe(false);
		expect(streamNotificationDrip('b')).toBe(false);

		vi.advanceTimersByTime(Time.Minute * 9);
		expect(streamNotificationDrip('a')).toBe(true);

		vi.advanceTimersByTime(Time.Minute);
		expect(streamNotificationDrip('a')).toBe(false);
	});
});
