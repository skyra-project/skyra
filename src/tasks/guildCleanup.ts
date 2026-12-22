import { deleteSettingsCached } from '#lib/database';
import { ResponseType, Task, type PartialResponseValue } from '#lib/schedule';
import { days, minutes } from '#utils/common';
import { envParseString } from '@skyra/env-utilities';
import { removeEventSubscription } from '@skyra/twitch-helpers';
import { Status, type Snowflake } from 'discord.js';

const RetentionTime = days(30);

/**
 * How many guilds can be due without a confirmation. More than these may mean that something is wrong.
 */
const UnconfirmedLimit = 100;

/**
 * How many guilds can be deleted per day, so a mistake can be noticed before everything is gone.
 */
const DailyLimit = 2000;

/**
 * Deletes the data of the guilds Skyra was removed from at least 30 days ago.
 *
 * A guild only counts as removed if it is missing both from the cache, which keeps the unavailable guilds, and from the
 * list Discord returns. The time starts over if it shows up in either of them on any of the daily runs.
 */
export class UserTask extends Task {
	public async run(): Promise<PartialResponseValue | null> {
		// A development bot is in other guilds, so it would delete the data of all the others:
		if (this.container.client.dev) return { type: ResponseType.Finished };

		// The cache is incomplete until all shards are ready:
		if (!this.#isReady()) return { type: ResponseType.Update, value: new Date(Date.now() + minutes(5)) };

		const { client, logger, prisma } = this.container;
		const guildIds = await this.#fetchGuildIds();
		const isPresent = (guildId: Snowflake) => client.guilds.cache.has(guildId) || guildIds.has(guildId);

		// 1. Forget the removals of the guilds Skyra is in:
		const removals = await prisma.guildRemoval.findMany({ orderBy: { removedAt: 'asc' } });
		const returned = removals.filter((removal) => isPresent(removal.guildId)).map((removal) => removal.guildId);
		if (returned.length) await prisma.guildRemoval.deleteMany({ where: { guildId: { in: returned } } });

		// 2. Record the removals that were missed, for example because Skyra was offline:
		const known = new Set(removals.map((removal) => removal.guildId));
		const missed = (await this.#fetchStoredGuildIds()).filter((guildId) => !known.has(guildId) && !isPresent(guildId));
		if (missed.length) {
			const removedAt = new Date();
			await prisma.guildRemoval.createMany({ data: missed.map((guildId) => ({ guildId, removedAt })), skipDuplicates: true });
			logger.info(`[GUILD CLEANUP] Recorded ${missed.length} guilds, their data will be deleted in 30 days.`);
		}

		// 3. Delete the data of the guilds that were removed long ago:
		const before = new Date(Date.now() - RetentionTime);
		const due = removals.filter((removal) => removal.removedAt < before && !isPresent(removal.guildId));
		const confirmedUntil = new Date(envParseString('GUILD_CLEANUP_CONFIRMED_UNTIL', ''));
		// An invalid or missing date confirms nothing:
		const unconfirmed = due.filter((removal) => !(removal.removedAt < confirmedUntil));
		if (unconfirmed.length > UnconfirmedLimit) {
			throw new Error(
				`Did not delete any guild, as ${unconfirmed.length} are due. If this is expected, set GUILD_CLEANUP_CONFIRMED_UNTIL to a date after they were recorded.`
			);
		}

		let count = 0;
		for (const { guildId } of due.slice(0, DailyLimit)) {
			// Check again, as this can take a while:
			if (!this.#isReady()) break;
			if (client.guilds.cache.has(guildId)) continue;
			if (await this.#deleteGuild(guildId, before)) count++;
		}

		if (count) logger.info(`[GUILD CLEANUP] Deleted the data of ${count} guilds.`);
		return null;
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
			if (guilds.size < limit) return guildIds;

			after = guilds.lastKey();
		}
	}

	async #fetchStoredGuildIds() {
		const entries = await this.container.prisma.$queryRaw<{ id: Snowflake }[]>`
			SELECT id FROM public.guilds
			UNION SELECT guild_id FROM public.moderation
			UNION SELECT guild_id FROM public.guild_subscription
			UNION SELECT data->>'guildID' FROM public.schedule WHERE data->>'guildID' IS NOT NULL;
		`;
		return entries.map((entry) => entry.id);
	}

	async #deleteGuild(guildId: Snowflake, before: Date) {
		const { prisma, schedule } = this.container;
		const subscriptions = await prisma.guildSubscription.findMany({ where: { guildId }, select: { subscriptionId: true } });

		const deleted = await prisma.$transaction(
			async (trx) => {
				// If Skyra was invited back in the meantime, the removal no longer exists:
				const { count } = await trx.guildRemoval.deleteMany({ where: { guildId, removedAt: { lt: before } } });
				if (count === 0) return false;

				await trx.guild.deleteMany({ where: { id: guildId } });
				await trx.moderation.deleteMany({ where: { guildId } });
				await trx.guildSubscription.deleteMany({ where: { guildId } });
				await trx.schedule.deleteMany({ where: { data: { path: ['guildID'], equals: guildId } } });
				return true;
			},
			{ timeout: minutes(1) }
		);
		if (!deleted) return false;

		deleteSettingsCached(guildId);
		schedule.forgetGuild(guildId);
		for (const { subscriptionId } of subscriptions) await this.#deleteUnusedTwitchSubscription(subscriptionId);
		return true;
	}

	async #deleteUnusedTwitchSubscription(id: number) {
		const { logger, prisma } = this.container;
		const subscription = await prisma.twitchSubscription.findFirst({ where: { id, guildSubscription: { none: {} } } });
		if (!subscription) return;

		try {
			await removeEventSubscription(subscription.subscriptionId);
			await prisma.twitchSubscription.delete({ where: { id } });
		} catch (error) {
			// It has no data from the guild, so do not stop the cleanup:
			logger.error(error);
		}
	}
}
