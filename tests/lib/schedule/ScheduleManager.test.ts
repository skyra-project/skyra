import { ResponseType, ScheduleEntry, ScheduleManager } from '#lib/schedule';
import { container } from '@sapphire/framework';
import { Time } from '@sapphire/time-utilities';

describe('ScheduleManager', () => {
	const schedule = { findMany: vi.fn(), deleteMany: vi.fn() };
	const { prisma } = container;

	beforeEach(() => {
		vi.useFakeTimers();
		container.prisma = { schedule } as unknown as typeof prisma;
	});

	afterEach(() => {
		vi.useRealTimers();
		container.prisma = prisma;
	});

	test('GIVEN a task whose removal fails THEN removes it later without running it again', async () => {
		schedule.findMany.mockResolvedValueOnce([{ id: 1, taskId: 'moderationEndBan', time: new Date(), recurring: null, catchUp: true, data: {} }]);
		schedule.deleteMany.mockRejectedValueOnce(new Error('Offline')).mockResolvedValue({ count: 1 });
		const error = vi.spyOn(container.logger, 'error').mockReturnValue(undefined);
		const run = vi.fn(() => ({ type: ResponseType.Finished }));
		const task = vi.spyOn(ScheduleEntry.prototype, 'task', 'get').mockReturnValue({ enabled: true, run } as never);

		const manager = new ScheduleManager();
		await manager.init();
		await manager.execute();
		expect(manager.queue).toHaveLength(1);

		vi.setSystemTime(Date.now() + Time.Minute);
		await manager.execute();
		expect(manager.queue).toHaveLength(0);
		expect(run).toHaveBeenCalledTimes(1);
		expect(error).toHaveBeenCalledTimes(1);

		manager.destroy();
		task.mockRestore();
		error.mockRestore();
	});
});
