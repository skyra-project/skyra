import { sendStreamNotification } from '#utils/twitch';
import type { GuildTextBasedChannelTypes } from '@sapphire/discord.js-utilities';
import { container } from '@sapphire/framework';
import { Time } from '@sapphire/time-utilities';
import { TwitchEventSubTypes } from '@skyra/twitch-helpers';
import { DiscordAPIError } from 'discord.js';

describe('sendStreamNotification', () => {
	const { StreamOnline, StreamOffline } = TwitchEventSubTypes;
	const createChannel = (id: string) => {
		const send = vi.fn(async () => {});
		return { send, channel: { id, send } as unknown as GuildTextBasedChannelTypes };
	};

	beforeEach(() => void vi.useFakeTimers());
	afterEach(() => void vi.useRealTimers());

	test('GIVEN repeated notifications THEN only skips those within 10 minutes', async () => {
		const { send, channel } = createChannel('1');
		const other = createChannel('2');
		await sendStreamNotification('a', channel, StreamOnline, {});
		await sendStreamNotification('a', other.channel, StreamOnline, {});
		expect(send).toHaveBeenCalledTimes(1);
		expect(other.send).toHaveBeenCalledTimes(1);

		vi.advanceTimersByTime(Time.Minute * 9);
		await sendStreamNotification('a', channel, StreamOnline, {});
		expect(send).toHaveBeenCalledTimes(1);

		vi.advanceTimersByTime(Time.Minute);
		await sendStreamNotification('a', channel, StreamOnline, {});
		expect(send).toHaveBeenCalledTimes(2);
	});

	test('GIVEN a stream that keeps dropping THEN sends when it comes back only once', async () => {
		const { send, channel } = createChannel('1');
		const types = Array.from({ length: 4 }, () => [StreamOnline, StreamOffline]).flat();
		await Promise.all(types.map((type) => sendStreamNotification('b', channel, type, { content: type })));
		expect(send.mock.calls).toEqual([[{ content: StreamOnline }], [{ content: StreamOffline }], [{ content: StreamOnline }]]);
	});

	test('GIVEN a notification that Discord rejects THEN sends the next one and logs only the type', async () => {
		const error = vi.spyOn(container.logger, 'error').mockReturnValue(undefined);
		const { send, channel } = createChannel('1');
		send.mockRejectedValueOnce(new TypeError('typed'));

		await sendStreamNotification('c', channel, StreamOnline, {});
		await sendStreamNotification('c', channel, StreamOnline, {});
		expect(send).toHaveBeenCalledTimes(2);
		expect(error.mock.calls).toEqual([['[TWITCH] Failed to announce a stream in channel 1: TypeError']]);
	});

	test('GIVEN a notification that Discord rejects with a code THEN logs the code', async () => {
		const error = vi.spyOn(container.logger, 'error').mockReturnValue(undefined);
		const { send, channel } = createChannel('1');
		send.mockRejectedValueOnce(new DiscordAPIError({ code: 50013, message: 'typed' }, 50013, 403, 'POST', 'typed', {}));

		await sendStreamNotification('e', channel, StreamOnline, {});
		expect(error.mock.calls).toEqual([['[TWITCH] Failed to announce a stream in channel 1: DiscordAPIError 50013']]);
	});

	test('GIVEN an offline notification that Discord rejects THEN does not repeat the online one', async () => {
		vi.spyOn(container.logger, 'error').mockReturnValue(undefined);
		const { send, channel } = createChannel('1');
		await sendStreamNotification('d', channel, StreamOnline, {});
		send.mockRejectedValueOnce(new Error('typed'));
		await sendStreamNotification('d', channel, StreamOffline, {});
		await sendStreamNotification('d', channel, StreamOnline, {});
		expect(send).toHaveBeenCalledTimes(2);
	});
});
