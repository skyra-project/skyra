import { readSettings } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getAction } from '#lib/moderation/actions';
import type { ModerationAction } from '#lib/moderation/actions/base/ModerationAction';
import { RoleModerationAction } from '#lib/moderation/actions/base/RoleModerationAction';
import type { ModerationManager } from '#lib/moderation/managers/ModerationManager';
import { ResponseType, Task, type PartialResponseValue } from '#lib/schedule';
import { hours, minutes, seconds } from '#utils/common';
import { getLogPrefix, getModeration } from '#utils/functions';
import type { SchemaKeys } from '#utils/moderationConstants';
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

	public async run(data: ModerationData<T>): Promise<PartialResponseValue> {
		const guild = this.container.client.guilds.cache.get(data.guildID);
		// If the guild is not available, cancel the task.
		if (isNullish(guild)) return { type: ResponseType.Ignore };

		// If the guild is not available, run the task again in 20 seconds.
		if (!guild.available) return { type: ResponseType.Update, value: new Date(Date.now() + seconds(20)) };

		try {
			// If the entry is already complete, Skyra restarted before the task was removed.
			const entry = await getModeration(guild).fetch(data.caseID);
			if (entry?.isCompleted()) return { type: ResponseType.Finished };

			const skip = this.#handled.has(data.id) || (entry !== null && (await this.#isReplaced(guild, entry)));
			if (!skip) await this.#handle(guild, data);

			// Mark the moderation entry as complete.
			await getModeration(guild).complete(data.caseID);
		} catch (error) {
			return this.#handleError(guild, data, error);
		}

		this.#handled.delete(data.id);
		return { type: ResponseType.Finished };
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
	 * Whether there is a newer entry for the same role, in which case that one decides when the role is removed.
	 */
	async #isReplaced(guild: Guild, entry: ModerationManager.Entry) {
		if (!(getAction(entry.type) instanceof RoleModerationAction)) return false;

		const entries = await getModeration(guild).fetch({ userId: entry.userId });
		return [...entries.values()].some((other) => other.id > entry.id && other.type === entry.type && !other.isUndo() && !other.isArchived());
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

	async #handleError(guild: Guild, data: ModerationData<T>, error: unknown): Promise<PartialResponseValue> {
		if (error instanceof DiscordAPIError && error.code === RESTJSONErrorCodes.TargetUserIsNotConnectedToVoice) {
			this.container.logger.warn(`${getLogPrefix(this)} Case ${data.caseID} from ${data.guildID} did not end: user is not in a voice channel`);
			return { type: ResponseType.Finished };
		}

		if (this.#isTemporary(error) && Date.now() < (await this.#fetchRetryLimit(guild, data))) {
			return { type: ResponseType.Update, value: new Date(Date.now() + minutes(5)) };
		}

		// Let the schedule report the error:
		this.#handled.delete(data.id);
		throw error;
	}

	/**
	 * Retries last until 24 hours after the entry expired, or after Skyra started if that was later.
	 */
	async #fetchRetryLimit(guild: Guild, data: ModerationData<T>) {
		const startTimestamp = Date.now() - process.uptime() * 1000;
		try {
			// The time of the task changes with each retry, so use the time the entry expires:
			const entry = await getModeration(guild).fetch(data.caseID);
			return Math.max(entry?.expiresTimestamp ?? 0, startTimestamp) + hours(24);
		} catch {
			// The database is not available, so the time is unknown:
			return Infinity;
		}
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
