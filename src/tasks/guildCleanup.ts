import { deleteSettingsCached } from '#lib/database';
import { api } from '#lib/discord/Api';
import { ResponseType, Task, type PartialResponseValue } from '#lib/schedule';
import { Events } from '#lib/types';
import { days, minutes, seconds } from '#utils/common';
import { isMainClient } from '#utils/functions';
import { partition } from '@sapphire/iterator-utilities';
import { chunk, isNullishOrEmpty } from '@sapphire/utilities';
import { envIsDefined, envParseString } from '@skyra/env-utilities';
import { BaseUrlHelix, fetchBearer } from '@skyra/twitch-helpers';
import { DiscordAPIError, RESTJSONErrorCodes, Status, type Snowflake } from 'discord.js';

const RetentionTime = days(30);

const ConfirmationKey = 'GUILD_CLEANUP_CONFIRM_RECORDED_BEFORE';

/**
 * How many guilds can be due without a confirmation. More than these may mean that something is wrong.
 */
const UnconfirmedLimit = 100;

/**
 * How many guilds can be deleted per run, so a mistake can be noticed before everything is gone.
 */
const RunLimit = 2000;

/**
 * How many guilds can fail per run. Discord blocks the bot after 10,000 invalid requests in 10 minutes, so do not ask for
 * every guild if it refuses all of them.
 */
const FailureLimit = 100;

const ReturnedError = new Error('Skyra may have been invited back');

/**
 * Deletes the data of the guilds Skyra was removed from at least 30 days ago.
 *
 * A guild only counts as removed if it is missing both from the cache, which keeps the unavailable guilds, and from the
 * list Discord returns. The time starts over if it shows up in either of them on any of the daily runs. Before deleting
 * a guild, Discord also has to confirm that Skyra is not in it.
 *
 * No other bot can use the same database, as this would delete the data of all the guilds that only the other bot is in.
 */
export class UserTask extends Task {
	/**
	 * The guilds that failed in the previous runs, from the first to the last attempt. They go last in that order, so they
	 * cannot block the others, nor each other.
	 */
	readonly #failed = new Set<Snowflake>();

	public async run({ id }: { id: number }): Promise<PartialResponseValue> {
		// This task is only for the main bot. The bots must not share a database, see `isMainClient`:
		if (!isMainClient()) return { type: ResponseType.Ignore };

		// The cache is incomplete until all shards are ready:
		if (!this.#isReady()) return { type: ResponseType.Update, value: new Date(Date.now() + minutes(5)) };

		const { client, logger, prisma, schedule } = this.container;
		const guildIds = await this.#fetchGuildIds();
		await this.#removeLeftGuilds(guildIds);
		const isPresent = (guildId: Snowflake) => client.guilds.cache.has(guildId) || guildIds.has(guildId);

		// 1. Forget the removals of the guilds Skyra is in:
		const removals = await prisma.guildRemoval.findMany({ orderBy: { removedAt: 'asc' } });
		const returned = removals.filter((removal) => isPresent(removal.guildId)).map((removal) => removal.guildId);
		// PostgreSQL supports up to 32,767 values per query:
		for (const ids of chunk(returned, 10_000)) await prisma.guildRemoval.deleteMany({ where: { guildId: { in: ids } } });

		// 2. Record the removals that were missed, for example because Skyra was offline:
		const known = new Set(removals.map((removal) => removal.guildId));
		const missed = (await this.#fetchStoredGuildIds()).filter((guildId) => !known.has(guildId) && !isPresent(guildId));
		if (missed.length) {
			const removedAt = new Date();
			for (const ids of chunk(missed, 10_000)) {
				await prisma.guildRemoval.createMany({ data: ids.map((guildId) => ({ guildId, removedAt })), skipDuplicates: true });
			}
			logger.info(`[GUILD CLEANUP] Recorded ${missed.length} guilds, their data will be deleted in 30 days.`);
		}

		// 3. Delete the data of the guilds that were removed long ago:
		const before = new Date(Date.now() - RetentionTime);
		const confirmedBefore = this.#getConfirmedDate(before);
		const due = removals.filter((removal) => removal.removedAt < before && !isPresent(removal.guildId));
		const [confirmed, unconfirmed] = partition(due, (removal) => removal.removedAt < confirmedBefore);
		const isHeldBack = unconfirmed.length > UnconfirmedLimit;

		// Save the next run first, otherwise a restart in the middle of this one would start another:
		await schedule.reschedule(id, Date.now() + days(1));

		// The unconfirmed ones go first, otherwise they would pile up while there are many confirmed ones:
		const queue = isHeldBack ? confirmed : [...unconfirmed, ...confirmed];
		const queuedIds = new Set(queue.map((removal) => removal.guildId));
		const failedBefore = [...this.#failed].filter((guildId) => queuedIds.has(guildId));
		const others = [...queuedIds].filter((guildId) => !this.#failed.has(guildId));

		let count = 0;
		let failed = 0;
		for (const guildId of [...others, ...failedBefore]) {
			// Check again, as this can take a while:
			if (count === RunLimit || failed === FailureLimit || !this.#isReady()) break;
			if (client.guilds.cache.has(guildId)) continue;

			try {
				const deleted = await this.#deleteGuild(guildId, before);
				this.#failed.delete(guildId);
				if (!deleted) continue;

				count++;
				logger.info(`[GUILD CLEANUP] Deleted the data of guild ${guildId}.`);
			} catch (error) {
				failed++;
				// Move it to the end:
				this.#failed.delete(guildId);
				this.#failed.add(guildId);
				logger.error(`[GUILD CLEANUP] Could not delete the data of guild ${guildId}:`, error);
			}
		}

		if (count) logger.info(`[GUILD CLEANUP] Deleted the data of ${count} guilds.`);
		if (failed === FailureLimit) this.#report(id, `Stopped until the next run, as ${failed} guilds could not be deleted. See the log.`);
		else if (failed) this.#report(id, `Could not delete the data of ${failed} guilds, see the log.`);
		if (isHeldBack) {
			const first = unconfirmed[0].removedAt;
			const last = unconfirmed.at(-1)!.removedAt;
			this.#report(
				id,
				`Held back ${unconfirmed.length} guilds, recorded as removed from ${first.toISOString()} to ${last.toISOString()}. ` +
					`If this is expected, set ${ConfirmationKey} to ${new Date(last.getTime() + 1).toISOString()} to delete them.`
			);
		}

		// 4. Remove the Twitch subscriptions that no guild uses anymore:
		await this.#deleteUnusedTwitchSubscriptions().catch((error) => logger.error(error));

		// The next run is saved already:
		return { type: ResponseType.Ignore };
	}

	/**
	 * Reports an error without stopping the run.
	 */
	#report(id: number, message: string) {
		const entry = this.container.schedule.queue.find((entry) => entry.id === id);
		if (entry) this.container.client.emit(Events.TaskError, new Error(message), { piece: this, entry });
	}

	/**
	 * Gets the date before which all recorded removals are confirmed. It cannot be later than the ones that are due,
	 * otherwise it would also confirm removals that nobody has looked at.
	 */
	#getConfirmedDate(before: Date) {
		const value = process.env[ConfirmationKey];
		if (isNullishOrEmpty(value)) return new Date(0);

		const date = new Date(value);
		if (date <= before) return date;
		throw new Error(`Did not delete any guild, as ${ConfirmationKey} is not a valid date from at least 30 days ago: ${value}`);
	}

	/**
	 * Removes the guilds that Skyra left while a shard was disconnected from the cache, as discord.js keeps them.
	 */
	async #removeLeftGuilds(guildIds: ReadonlySet<Snowflake>) {
		const { client, logger } = this.container;
		const missing = client.guilds.cache.filter((guild) => guild.available && !guildIds.has(guild.id));
		// More than these may mean that the list is incomplete:
		if (missing.size > UnconfirmedLimit) {
			logger.warn(`[GUILD CLEANUP] Kept ${missing.size} guilds in the cache that are missing from Discord's list.`);
			return;
		}

		for (const [guildId, guild] of missing) {
			try {
				// Skyra may have been invited back while waiting, which adds the guild to the cache again:
				if (!(await this.#isRemoved(guildId)) || client.guilds.cache.get(guildId) !== guild) continue;

				// The same as discord.js does when it receives the event:
				for (const channelId of guild.channels.cache.keys()) client.channels.cache.delete(channelId);
				client.voice.adapters.get(guildId)?.destroy();
				client.guilds.cache.delete(guildId);
			} catch (error) {
				logger.error(`[GUILD CLEANUP] Could not check guild ${guildId}:`, error);
			}
		}
	}

	/**
	 * Asks Discord whether Skyra is no longer in a guild. Any unclear answer throws.
	 */
	async #isRemoved(guildId: Snowflake) {
		try {
			await api().guilds.get(guildId);
			return false;
		} catch (error) {
			if (error instanceof DiscordAPIError && error.code === RESTJSONErrorCodes.UnknownGuild) return true;
			throw error;
		}
	}

	#isReady() {
		const { options, ws } = this.container.client;
		return ws.status === Status.Ready && ws.shards.size === options.shardCount && ws.shards.every((shard) => shard.status === Status.Ready);
	}

	async #fetchGuildIds() {
		const guildIds = new Set<Snowflake>();
		const limit = 200;
		let after: Snowflake | undefined;
		while (true) {
			const guilds = await this.container.client.guilds.fetch({ limit, after });
			for (const guildId of guilds.keys()) guildIds.add(guildId);
			// A page can be incomplete, so only an empty one is the last:
			if (guilds.size === 0) return guildIds;

			after = guilds.lastKey();
		}
	}

	async #fetchStoredGuildIds() {
		const entries = await this.container.prisma.$queryRaw<{ id: Snowflake }[]>`
			SELECT id FROM public.guilds
			UNION SELECT guild_id FROM public.moderation
			UNION SELECT guild_id FROM public.guild_subscription
			UNION SELECT data->>'guildID' FROM public.schedule WHERE data->>'guildID' IS NOT NULL
			UNION SELECT data->>'guildId' FROM public.schedule WHERE data->>'guildId' IS NOT NULL;
		`;
		return entries.map((entry) => entry.id);
	}

	async #deleteGuild(guildId: Snowflake, before: Date) {
		const { client, prisma, schedule } = this.container;
		let removed = true;
		const promise = prisma.$transaction(
			async (trx) => {
				// If Skyra was invited back in the meantime, the removal no longer exists:
				const { count } = await trx.guildRemoval.deleteMany({ where: { guildId, removedAt: { lt: before } } });
				if (count === 0) return false;

				await trx.guild.deleteMany({ where: { id: guildId } });
				await trx.moderation.deleteMany({ where: { guildId } });
				await trx.guildSubscription.deleteMany({ where: { guildId } });
				// The moderation tasks use `guildID`, and the lockdowns `guildId`:
				await trx.schedule.deleteMany({
					where: { OR: [{ data: { path: ['guildID'], equals: guildId } }, { data: { path: ['guildId'], equals: guildId } }] }
				});

				// The removal is locked until this ends, so `guildCreate` cannot stop it. Undo everything instead. The event
				// can also be late, so ask Discord as well:
				removed = await this.#isRemoved(guildId);
				if (!removed || !this.#isReady() || client.guilds.cache.has(guildId)) throw ReturnedError;
				return true;
			},
			{ timeout: minutes(1) }
		);

		const deleted = await promise.catch((error) => {
			if (error === ReturnedError) return false;
			throw error;
		});
		if (!deleted) {
			// The old removal is back as well. If Skyra leaves again and that is missed, the 30 days have to start over, so
			// forget it, unless there is a newer one by now:
			if (!removed) await prisma.guildRemoval.deleteMany({ where: { guildId, removedAt: { lt: before } } });
			return false;
		}

		deleteSettingsCached(guildId);
		schedule.forgetGuild(guildId);
		return true;
	}

	async #deleteUnusedTwitchSubscriptions() {
		if (!envIsDefined('TWITCH_CLIENT_ID', 'TWITCH_CLIENT_SECRET', 'TWITCH_EVENT_SUB_SECRET')) return;

		const { logger, prisma } = this.container;
		const where = { guildSubscription: { none: {} } };
		for (const { id, subscriptionId } of await prisma.twitchSubscription.findMany({ where })) {
			try {
				const token = await fetchBearer();
				await prisma.$transaction(
					async (trx) => {
						// If a guild started using it in the meantime, keep it. If Twitch fails, this is undone:
						const { count } = await trx.twitchSubscription.deleteMany({ where: { id, ...where } });
						if (count) await this.#deleteTwitchSubscription(subscriptionId, token);
					},
					{ timeout: minutes(1) }
				);
			} catch (error) {
				logger.error(error);
			}
		}
	}

	/**
	 * Deletes a subscription at Twitch. Unlike `removeEventSubscription`, this throws if the request fails.
	 */
	async #deleteTwitchSubscription(subscriptionId: string, token: string) {
		const url = new URL(`${BaseUrlHelix}/eventsub/subscriptions`);
		url.searchParams.append('id', subscriptionId);

		const headers = { 'Client-ID': envParseString('TWITCH_CLIENT_ID'), Authorization: `Bearer ${token}` };
		// The row is locked until this ends, so stop well before the transaction does:
		const response = await fetch(url, { method: 'DELETE', headers, signal: AbortSignal.timeout(seconds(10)) });
		// A 404 means that it was already deleted:
		if (!response.ok && response.status !== 404) throw new Error(`Failed to delete a Twitch subscription: ${response.status}`);
	}
}
