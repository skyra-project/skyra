import { readSettings } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { ModerationMessageListener } from '#lib/moderation';
import type { GuildMessage } from '#lib/types';
import { findInvites } from '#utils/Links/MessageInvites';
import { Colors } from '#utils/constants';
import { deleteMessage, sendTemporaryMessage } from '#utils/functions';
import { getFullEmbedAuthor } from '#utils/util';
import { EmbedBuilder } from '@discordjs/builders';
import { ApplyOptions } from '@sapphire/decorators';
import type { TFunction } from '@sapphire/plugin-i18next';
import type { TextChannel } from 'discord.js';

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
	protected async preProcess(message: GuildMessage): Promise<string[] | null> {
		if (message.content.length === 0) return null;

		const settings = await readSettings(message.guild);
		const invites = findInvites(message.content, settings.selfmodInvitesIgnoredCodes);
		if (invites === null) return [];

		const results = await Promise.allSettled(invites.map(({ code, url, official }) => (official ? this.scanLink(message, url, code) : url)));
		const resolved = results.map((result) => (result.status === 'fulfilled' ? result.value : null)).filter((invite) => invite !== null);
		if (resolved.length > 0) return resolved;

		// An invite that failed to load must not hide the others, so report it last.
		const failed = results.find((result) => result.status === 'rejected');
		if (failed) throw failed.reason;
		return null;
	}

	protected onDelete(message: GuildMessage) {
		return deleteMessage(message);
	}

	protected onAlert(message: GuildMessage, t: TFunction) {
		return sendTemporaryMessage(message, t(LanguageKeys.Events.Moderation.Messages.InviteFilterAlert, { user: message.author.toString() }));
	}

	protected onLogMessage(message: GuildMessage, t: TFunction, links: readonly string[]) {
		return new EmbedBuilder()
			.setColor(Colors.Red)
			.setAuthor(getFullEmbedAuthor(message.author, message.url))
			.setDescription(t(LanguageKeys.Events.Moderation.Messages.InviteFilterLog, { links, count: links.length }))
			.setFooter({ text: `#${(message.channel as TextChannel).name} | ${t(LanguageKeys.Events.Moderation.Messages.InviteFooter)}` })
			.setTimestamp();
	}

	private async scanLink(message: GuildMessage, url: string, code: string) {
		return (await this.fetchIfAllowedInvite(message, code)) ? null : url;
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
