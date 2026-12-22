import { readSettings } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { ModerationMessageListener } from '#lib/moderation';
import type { GuildMessage } from '#lib/types';
import { findInvites, type MessageInvite } from '#utils/Links/MessageInvites';
import { minutes } from '#utils/common';
import { Colors } from '#utils/constants';
import { deleteMessage, sendTemporaryMessage } from '#utils/functions';
import { getFullEmbedAuthor } from '#utils/util';
import { EmbedBuilder } from '@discordjs/builders';
import { ApplyOptions } from '@sapphire/decorators';
import type { TFunction } from '@sapphire/plugin-i18next';
import { RateLimitManager } from '@sapphire/ratelimits';
import { chunk, cutText, partition } from '@sapphire/utilities';
import type { TextChannel } from 'discord.js';

/** The most invites to look up at the same time. */
const BatchSize = 10;

@ApplyOptions<ModerationMessageListener.Options>({
	reasonLanguageKey: LanguageKeys.Events.Moderation.Messages.ModerationInvites,
	reasonLanguageKeyWithMaximum: LanguageKeys.Events.Moderation.Messages.ModerationInvitesWithMaximum,
	keyEnabled: 'selfmodInvitesEnabled',
	ignoredChannelsPath: 'selfmodInvitesIgnoredChannels',
	ignoredRolesPath: 'selfmodInvitesIgnoredRoles',
	softPunishmentPath: 'selfmodInvitesSoftAction',
	hardPunishmentPath: {
		action: 'selfmodInvitesHardAction',
		actionDuration: 'selfmodInvitesHardActionDuration',
		adder: 'invites'
	}
})
export class UserModerationMessageListener extends ModerationMessageListener {
	/** The extra batches that a server can look up, as all servers share the bot's limit of requests. */
	private readonly batches = new RateLimitManager(minutes(1), 10);

	protected async preProcess(message: GuildMessage): Promise<string[] | null> {
		if (message.content.length === 0) return null;

		const settings = await readSettings(message.guild);
		const invites = findInvites(message.content, settings.selfmodInvitesIgnoredCodes);
		if (invites === null) return [];

		// Only Discord's invites that are not cached need a request.
		const [pending, known] = partition(invites, ({ code, official }) => official && !message.client.invites.has(code));
		const blocked: string[] = [];
		const errors: unknown[] = [];
		for (const [index, batch] of [known, ...chunk(pending, BatchSize)].entries()) {
			if (index > 1) {
				if (blocked.length > 0) break;

				const limit = this.batches.acquire(message.guild.id);
				if (limit.limited) return [];
				limit.consume();
			}

			const results = await Promise.allSettled(batch.map((invite) => this.scanInvite(message, invite)));
			for (const result of results) {
				if (result.status === 'rejected') errors.push(result.reason);
				else if (result.value !== null) blocked.push(result.value);
			}
		}

		if (blocked.length > 0) return blocked;

		// An invite that failed to load must not hide the others, so report it last.
		if (errors.length > 0) throw errors[0];
		return null;
	}

	protected onDelete(message: GuildMessage) {
		return deleteMessage(message);
	}

	protected onAlert(message: GuildMessage, t: TFunction) {
		return sendTemporaryMessage(message, t(LanguageKeys.Events.Moderation.Messages.InviteFilterAlert, { user: message.author.toString() }));
	}

	protected onLogMessage(message: GuildMessage, t: TFunction, links: readonly string[]) {
		const description =
			links.length === 0
				? t(LanguageKeys.Events.Moderation.Messages.InviteFilterLogTooMany)
				: t(LanguageKeys.Events.Moderation.Messages.InviteFilterLog, { links, count: links.length });
		return new EmbedBuilder()
			.setColor(Colors.Red)
			.setAuthor(getFullEmbedAuthor(message.author, message.url))
			.setDescription(cutText(description, 4096))
			.setFooter({ text: `#${(message.channel as TextChannel).name} | ${t(LanguageKeys.Events.Moderation.Messages.InviteFooter)}` })
			.setTimestamp();
	}

	private async scanInvite(message: GuildMessage, { code, url, official }: MessageInvite) {
		return official && (await this.fetchIfAllowedInvite(message, code)) ? null : url;
	}

	private async fetchIfAllowedInvite(message: GuildMessage, code: string) {
		const settings = await readSettings(message.guild);

		const data = await message.client.invites.fetch(code);

		// Invalid invites should not be deleted.
		if (!data.valid) return true;

		// Invites that don't have a guild should be deleted.
		if (data.guildId === null) return false;

		// Invites that point to the own server should be allowed.
		if (data.guildId === message.guild.id) return true;

		// Invites from white-listed guilds should be allowed.
		if (settings.selfmodInvitesIgnoredGuilds.includes(data.guildId)) return true;

		// Any other invite should not be allowed.
		return false;
	}
}
