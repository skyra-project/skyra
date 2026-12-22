import { deleteSettingsCached } from '#lib/database';
import { ResponseType, Task, type PartialResponseValue } from '#lib/schedule';
import { days, minutes, seconds } from '#utils/common';
import { isMainClient } from '#utils/functions';
import { chunk, isNullishOrEmpty } from '@sapphire/utilities';
import { envIsDefined, envParseString } from '@skyra/env-utilities';
import { BaseUrlHelix, fetchBearer } from '@skyra/twitch-helpers';
import { Status, type Snowflake } from 'discord.js';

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

const ReturnedError = new Error('Skyra may have been invited back');

/**
 * Deletes the data of the guilds Skyra was removed from at least 30 days ago.
 *
 * A guild only counts as removed if it is missing both from the cache, which keeps the unavailable guilds, and from the
 * list Discord returns. The time starts over if it shows up in either of them on any of the daily runs.
 */
export class UserTask extends Task {
	public async run(): Promise<PartialResponseValue> {
		// Leave the task as it is, as it may be the main bot's:
		if (!isMainClient()) return { type: ResponseType.Ignore };

		// The cache is incomplete until all shards are ready:
		if (!this.#isReady()) return { type: ResponseType.Update, value: new Date(Date.now() + minutes(5)) };

		const { client, logger, prisma } = this.container;
		const guildIds = await this.#fetchGuildIds();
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
		const due = removals.filter((removal) => removal.removedAt < before && !isPresent(removal.guildId));
		const confirmedBefore = this.#getConfirmedDate();
		const unconfirmed = due.filter((removal) => removal.removedAt >= confirmedBefore);
		if (unconfirmed.length > UnconfirmedLimit) {
			throw new Error(
				`Did not delete any guild, as ${unconfirmed.length} are due. If this is expected, set ${ConfirmationKey} to a date after they were recorded.`
			);
		}

		let count = 0;
		for (const { guildId } of due.slice(0, RunLimit)) {
			// Check again, as this can take a while:
			if (!this.#isReady()) break;
			if (client.guilds.cache.has(guildId)) continue;
			if (await this.#deleteGuild(guildId, before)) count++;
		}

		if (count) logger.info(`[GUILD CLEANUP] Deleted the data of ${count} guilds.`);

		// 4. Remove the Twitch subscriptions that no guild uses anymore:
		await this.#deleteUnusedTwitchSubscriptions();

		// Do not use the recurring time, as it would be too soon if this run was late:
		return { type: ResponseType.Update, value: new Date(Date.now() + days(1)) };
	}

	/**
	 * Gets the date before which all recorded removals are confirmed. It cannot be in the future, otherwise it would also
	 * confirm the ones that are yet to be recorded.
	 */
	#getConfirmedDate() {
		const value = process.env[ConfirmationKey];
		if (isNullishOrEmpty(value)) return new Date(0);

		const date = new Date(value);
		if (date.getTime() <= Date.now()) return date;
		throw new Error(`Did not delete any guild, as ${ConfirmationKey} is not a valid date in the past: ${value}`);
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

				// The removal is locked until this ends, so `guildCreate` cannot stop it. Undo everything instead:
				if (!this.#isReady() || client.guilds.cache.has(guildId)) throw ReturnedError;
				return true;
			},
			{ timeout: minutes(1) }
		);

		const deleted = await promise.catch((error) => {
			if (error === ReturnedError) return false;
			throw error;
		});
		if (!deleted) return false;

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
