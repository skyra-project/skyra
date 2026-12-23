import { ResponseType, ScheduleEntry, type ResponseValue } from '#lib/schedule/manager/ScheduleEntry';
import { container } from '@sapphire/framework';
import { Cron, Time } from '@sapphire/time-utilities';
import type { Snowflake } from 'discord.js';

export class ScheduleManager {
	public queue: ScheduleEntry[] = [];
	private interval: NodeJS.Timeout | null = null;

	/**
	 * The responses that could not be saved, to try again without running their entries again.
	 */
	private readonly responses = new WeakMap<ScheduleEntry, ResponseValue>();

	public destroy() {
		this._clearInterval();
	}

	public async init() {
		const entries = await container.prisma.schedule.findMany();
		for (const entry of entries) this._insert(new ScheduleEntry(entry));
		this._checkInterval();
	}

	public async add<const Type extends ScheduleEntry.TaskId>(
		taskId: Type,
		timeResolvable: TimeResolvable,
		options: ScheduleManagerAddOptions<Type>
	) {
		if (!container.stores.get('tasks').has(taskId)) throw new Error(`The task '${taskId}' does not exist.`);

		const [time, cron] = this._resolveTime(timeResolvable);
		const entry = await ScheduleEntry.create({
			taskId,
			time,
			recurring: cron ? cron.cron : null,
			catchUp: options.catchUp ?? true,
			data: options.data
		});

		this._insert(entry);
		this._checkInterval();
		return entry;
	}

	public async reschedule(entityOrId: ScheduleEntry | number, time: Date | number) {
		if (typeof entityOrId === 'number') {
			entityOrId = this.queue.find((entry) => entry.id === entityOrId)!;
			if (!entityOrId) return false;
		}

		try {
			entityOrId.pause();

			await entityOrId.update({ time: new Date(time) });
			this.responses.delete(entityOrId);
			this._remove(entityOrId);
			this._insert(entityOrId);
		} finally {
			entityOrId.resume();
		}

		return true;
	}

	public async remove(entityOrId: ScheduleEntry | number) {
		if (typeof entityOrId === 'number') {
			entityOrId = this.queue.find((entity) => entity.id === entityOrId)!;
			if (!entityOrId) return false;
		}

		entityOrId.pause();
		try {
			await this._delete(entityOrId);
		} catch (error) {
			entityOrId.resume();
			throw error;
		}

		this._remove(entityOrId);
		this._checkInterval();
		return true;
	}

	/**
	 * Removes the entries of a guild from the queue, once they have been deleted from the database.
	 */
	public forgetGuild(guildId: Snowflake) {
		this.queue = this.queue.filter((entry) => {
			// The moderation tasks use `guildID`, and the lockdowns `guildId`:
			const data = entry.data as { guildID?: Snowflake; guildId?: Snowflake } | null;
			return data?.guildID !== guildId && data?.guildId !== guildId;
		});
	}

	public async execute() {
		if (this.queue.length) {
			// Process the active tasks, they're sorted by the time they end
			const now = Date.now();
			const execute: Promise<void>[] = [];
			for (const entry of this.queue) {
				if (entry.time.getTime() > now) break;
				execute.push(this._run(entry));
			}

			// Check if the Schedule has a task to run and run them if they exist
			if (!execute.length) return;
			await Promise.all(execute);
		}

		this._checkInterval();
	}

	private _insert(entity: ScheduleEntry) {
		const index = this.queue.findIndex((entry) => entry.time > entity.time);
		if (index === -1) this.queue.push(entity);
		else this.queue.splice(index, 0, entity);

		return entity;
	}

	private _remove(entity: ScheduleEntry) {
		const index = this.queue.indexOf(entity);
		if (index !== -1) this.queue.splice(index, 1);
	}

	private _delete(entity: ScheduleEntry) {
		// Unlike `delete`, this does not throw if the entry no longer exists:
		return container.prisma.schedule.deleteMany({ where: { id: entity.id } });
	}

	private async _run(entry: ScheduleEntry) {
		// Skip the entry if its last response is still being saved, or if something else is changing it:
		if (entry.paused) return;

		// Handle the response without waiting for the other entries, otherwise this one would run again if any of them
		// takes longer than the interval:
		let response = this.responses.get(entry);
		try {
			response ??= await entry.run();
			await this._handleResponse(response);
			this.responses.delete(entry);
		} catch (error) {
			container.logger.error(error);

			// The response could not be saved, so try only that again in a minute:
			if (!this.queue.includes(entry)) return;
			if (response) this.responses.set(entry, response);
			this._remove(entry);
			entry.time = new Date(Date.now() + Time.Minute);
			this._insert(entry);
			entry.resume();
		}
	}

	private async _handleResponse(response: ResponseValue) {
		// 1. If the response is to ignore, do nothing, the entry will be re-run.
		if (response.type === ResponseType.Ignore) {
			return;
		}

		response.entry.pause();

		// 2. If the response is to finish, remove the entry from the database and the cache.
		if (response.type === ResponseType.Finished) {
			await this._delete(response.entry);
			this._remove(response.entry);
			return;
		}

		// 3. If the response is to update the time, update the time in the database and the cache.
		let time: Date;
		if (response.type === ResponseType.Delay) {
			time = new Date(response.entry.time.getTime() + response.value);
		} else if (response.type === ResponseType.Update) {
			time = response.value;
		} else {
			throw new Error('Unreachable');
		}

		await response.entry.update({ time });

		const index = this.queue.findIndex((entity) => entity === response.entry);
		if (index === -1) return;

		this.queue.splice(index, 1);
		this._insert(response.entry);

		// Resume so it can be run again
		response.entry.resume();
	}

	/**
	 * Clear the current interval
	 */
	private _clearInterval(): void {
		if (this.interval) {
			clearInterval(this.interval);
			this.interval = null;
		}
	}

	/**
	 * Sets the interval when needed
	 */
	private _checkInterval(): void {
		if (!this.queue.length) {
			this._clearInterval();
		} else if (!this.interval) {
			this.interval = setInterval(this.execute.bind(this), container.client.options.schedule?.interval ?? 5000).unref();
		}
	}

	/**
	 * Resolve the time and cron
	 * @param time The time or Cron pattern
	 */
	private _resolveTime(time: TimeResolvable): [Date, Cron | null] {
		if (time instanceof Date) return [time, null];
		if (time instanceof Cron) return [time.next(), time];
		if (typeof time === 'number') return [new Date(time), null];
		if (typeof time === 'string') {
			const cron = new Cron(time);
			return [cron.next(), cron];
		}
		throw new Error('invalid time passed');
	}
}

export interface ScheduleManagerAddOptions<Type extends ScheduleEntry.TaskId> {
	/**
	 * If the task should try to catch up if the bot is down.
	 */
	catchUp?: boolean;

	/**
	 * The data to pass to the Task piece when the ScheduledTask is ready for execution.
	 */
	data: ScheduleEntry.TaskData[Type];
}

export type TimeResolvable = number | Date | string | Cron;
