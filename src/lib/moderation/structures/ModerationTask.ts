import { readSettings } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getAction } from '#lib/moderation/actions';
import type { ModerationAction } from '#lib/moderation/actions/base/ModerationAction';
import { RoleModerationAction } from '#lib/moderation/actions/base/RoleModerationAction';
import type { ModerationManager } from '#lib/moderation/managers/ModerationManager';
import { ResponseType, Task, type PartialResponseValue } from '#lib/schedule';
import { hours, minutes, seconds } from '#utils/common';
import { getLogPrefix, getModeration } from '#utils/functions';
import { TypeVariation, type SchemaKeys } from '#utils/moderationConstants';
import { Prisma } from '@prisma/client';
import { UserError } from '@sapphire/framework';
import { isNullish } from '@sapphire/utilities';
import { DiscordAPIError, HTTPError, RESTJSONErrorCodes, type Guild, type Snowflake } from 'discord.js';

const Root = LanguageKeys.Commands.Moderation;

const UnknownErrors: unknown[] = [
	RESTJSONErrorCodes.UnknownMember,
	RESTJSONErrorCodes.UnknownRole,
	RESTJSONErrorCodes.UnknownUser,
	RESTJSONErrorCodes.UnknownBan
];

const NetworkErrors: unknown[] = [
	'EAI_AGAIN',
	'ECONNREFUSED',
	'ECONNRESET',
	'ENOTFOUND',
	'EPIPE',
	'ETIMEDOUT',
	'UND_ERR_BODY_TIMEOUT',
	'UND_ERR_CONNECT_TIMEOUT',
	'UND_ERR_HEADERS_TIMEOUT',
	'UND_ERR_SOCKET'
];

// Prisma's connection and timeout errors:
const DatabaseErrors: unknown[] = ['P1001', 'P1002', 'P1008', 'P1017', 'P2024'];

export abstract class ModerationTask<T = unknown> extends Task {
	/**
	 * The tasks that were handled, but whose entry could not be completed yet.
	 */
	readonly #handled = new Set<number>();

	/**
	 * The tasks that are being retried, with the time they failed first.
	 */
	readonly #failing = new Map<number, number>();

	public async run(data: ModerationData<T>): Promise<PartialResponseValue> {
		const guild = this.container.client.guilds.cache.get(data.guildID);
		// If the guild is not available, cancel the task.
		if (isNullish(guild)) return { type: ResponseType.Ignore };

		// If the guild is not available, run the task again in 20 seconds.
		if (!guild.available) return { type: ResponseType.Update, value: new Date(Date.now() + seconds(20)) };

		try {
			// If the entry is not pending anymore, the task could not be removed at the time.
			const entry = await getModeration(guild).fetch(data.caseID);
			if (isNullish(entry) || entry.isArchived() || entry.isCompleted()) return this.#finish(data);

			if (!this.#handled.has(data.id)) {
				// The same can happen when a moderator changes the duration, so check that the entry has expired:
				if (entry.duration === null) return this.#finish(data);
				const expiresTimestamp = entry.expiresTimestamp ?? 0;
				if (expiresTimestamp > Date.now()) return { type: ResponseType.Update, value: new Date(expiresTimestamp) };

				// The failures from before the entry was extended do not count for the retry limit:
				if ((this.#failing.get(data.id) ?? 0) < expiresTimestamp) this.#failing.delete(data.id);

				if (!(await this.#isReplaced(guild, entry))) await this.#handle(guild, data);
			}

			// Mark the moderation entry as complete.
			await getModeration(guild).complete(data.caseID);
		} catch (error) {
			return this.#handleError(data, error);
		}

		return this.#finish(data);
	}

	protected async getActionData<ContextType = never>(
		guild: Guild,
		targetId: Snowflake,
		context?: ContextType
	): Promise<ModerationAction.Data<ContextType>> {
		const settings = await readSettings(guild);
		return {
			moderator: null,
			sendDirectMessage: settings.messagesModerationDm && (await this.container.prisma.user.fetchModerationDirectMessageEnabled(targetId)),
			context
		};
	}

	/**
	 * Whether the error means that there is nothing left to undo.
	 */
	protected isTargetGone(error: unknown) {
		if (error instanceof DiscordAPIError) return UnknownErrors.includes(error.code);
		return error instanceof UserError && (error.identifier === Root.ActionRequiredMember || error.identifier === Root.ActionRoleNotConfigured);
	}

	/**
	 * Whether there is a newer entry for the same role or ban, in which case that one decides when it is undone.
	 */
	async #isReplaced(guild: Guild, entry: ModerationManager.Entry) {
		const isBan = entry.type === TypeVariation.Ban;
		if (!isBan && !(getAction(entry.type) instanceof RoleModerationAction)) return false;

		// Skip the bans from the same minute, as `guildBanAdd` may have recorded this one again, without its duration:
		const minimumTime = isBan ? (entry.createdAt ?? 0) + minutes(1) : 0;
		const entries = await getModeration(guild).fetch({ userId: entry.userId });
		return [...entries.values()].some(
			(other) =>
				other.id > entry.id && other.type === entry.type && (other.createdAt ?? 0) >= minimumTime && !other.isUndo() && !other.isArchived()
		);
	}

	#finish(data: ModerationData<T>): PartialResponseValue {
		this.#handled.delete(data.id);
		this.#failing.delete(data.id);
		return { type: ResponseType.Finished };
	}

	async #handle(guild: Guild, data: ModerationData<T>) {
		try {
			await this.handle(guild, data);
		} catch (error) {
			// If there is nothing left to undo, complete the entry. Otherwise leave it pending, so moderators can see it.
			if (!this.isTargetGone(error)) throw error;
		}

		this.#handled.add(data.id);
	}

	#handleError(data: ModerationData<T>, error: unknown): PartialResponseValue {
		if (error instanceof DiscordAPIError && error.code === RESTJSONErrorCodes.TargetUserIsNotConnectedToVoice) {
			this.container.logger.warn(`${getLogPrefix(this)} Case ${data.caseID} from ${data.guildID} did not end: user is not in a voice channel`);
			return this.#finish(data);
		}

		// Retry for 24 hours since the first failure, or since Skyra started if that was later:
		const failedAt = this.#failing.get(data.id) ?? Date.now();
		if (this.#isTemporary(error) && Date.now() < failedAt + hours(24)) {
			this.#failing.set(data.id, failedAt);
			return { type: ResponseType.Update, value: new Date(Date.now() + minutes(5)) };
		}

		// Let the schedule report the error:
		this.#finish(data);
		throw error;
	}

	#isTemporary(error: unknown) {
		// HTTPError is only thrown for 5xx, and AbortError when the request times out:
		if (error instanceof HTTPError) return true;
		if (error instanceof Prisma.PrismaClientInitializationError) return true;
		// The first query after losing the connection throws this one:
		if (error instanceof Prisma.PrismaClientUnknownRequestError) return true;
		if (error instanceof Prisma.PrismaClientKnownRequestError) return DatabaseErrors.includes(error.code);
		return error instanceof Error && (error.name === 'AbortError' || NetworkErrors.includes((error as NodeJS.ErrnoException).code));
	}

	protected abstract handle(guild: Guild, data: ModerationData<T>): unknown;
}

export interface ModerationData<T = unknown> {
	/**
	 * The ID of the task.
	 */
	id: number;
	[SchemaKeys.Case]: number;
	[SchemaKeys.Guild]: string;
	[SchemaKeys.User]: string;
	[SchemaKeys.Duration]: number;
	[SchemaKeys.ExtraData]: T;
	scheduleRetryCount?: number;
}
