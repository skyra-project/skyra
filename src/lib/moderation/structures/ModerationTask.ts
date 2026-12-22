import { readSettings } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import type { ModerationAction } from '#lib/moderation/actions/base/ModerationAction';
import { ResponseType, Task, type PartialResponseValue } from '#lib/schedule';
import { hours, minutes } from '#utils/common';
import { getLogPrefix, getModeration } from '#utils/functions';
import type { SchemaKeys } from '#utils/moderationConstants';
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

export abstract class ModerationTask<T = unknown> extends Task {
	public async run(data: ModerationData<T>): Promise<PartialResponseValue> {
		const guild = this.container.client.guilds.cache.get(data.guildID);
		// If the guild is not available, cancel the task.
		if (isNullish(guild)) return { type: ResponseType.Ignore };

		// If the guild is not available, re-schedule the task by creating
		// another with the same data but happening 20 seconds later.
		if (!guild.available) return { type: ResponseType.Delay, value: 20000 };

		// Run the abstract handle function.
		try {
			await this.handle(guild, data);
		} catch (error) {
			// If there is nothing left to undo, complete the entry. Otherwise leave it pending, so moderators can see it.
			if (!this.isTargetGone(error)) return this.#handleError(guild, data, error);
		}

		// Mark the moderation entry as complete.
		await getModeration(guild).complete(data.caseID);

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

	async #handleError(guild: Guild, data: ModerationData<T>, error: unknown): Promise<PartialResponseValue> {
		if (error instanceof DiscordAPIError && error.code === RESTJSONErrorCodes.TargetUserIsNotConnectedToVoice) {
			this.container.logger.warn(`${getLogPrefix(this)} Case ${data.caseID} from ${data.guildID} did not end: user is not in a voice channel`);
			return { type: ResponseType.Finished };
		}

		if (this.#isTemporary(error)) {
			// The time of the task changes with each retry, so use the time the entry expires:
			const entry = await getModeration(guild).fetch(data.caseID);
			if (Date.now() < (entry?.expiresTimestamp ?? 0) + hours(24)) {
				return { type: ResponseType.Update, value: new Date(Date.now() + minutes(5)) };
			}
		}

		// Let the schedule report the error:
		throw error;
	}

	#isTemporary(error: unknown) {
		// HTTPError is only thrown for 5xx, and AbortError when the request times out:
		if (error instanceof HTTPError) return true;
		return error instanceof Error && (error.name === 'AbortError' || NetworkErrors.includes((error as NodeJS.ErrnoException).code));
	}

	protected abstract handle(guild: Guild, data: ModerationData<T>): unknown;
}

export interface ModerationData<T = unknown> {
	[SchemaKeys.Case]: number;
	[SchemaKeys.Guild]: string;
	[SchemaKeys.User]: string;
	[SchemaKeys.Duration]: number;
	[SchemaKeys.ExtraData]: T;
	scheduleRetryCount?: number;
}
