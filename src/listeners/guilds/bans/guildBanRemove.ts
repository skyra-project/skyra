import { readSettings } from '#lib/database';
import { ModerationActions } from '#lib/moderation';
import { minutes } from '#utils/common';
import { getModeration } from '#utils/functions';
import { TypeMetadata, TypeVariation } from '#utils/moderationConstants';
import { Listener } from '@sapphire/framework';
import { isNullish } from '@sapphire/utilities';
import type { GuildBan } from 'discord.js';

export class UserListener extends Listener {
	public async run(ban: GuildBan) {
		if (!ban.guild.available) return;
		await Promise.all([this.#completeTimedBan(ban), this.#recordUnban(ban)]);
	}

	/**
	 * Completes the timed ban of the user, otherwise it would lift their next ban when it ends.
	 */
	async #completeTimedBan({ guild, user }: GuildBan) {
		const filter = (entry: { duration: number | null }) => entry.duration !== null;
		const entry = await ModerationActions.ban.retrieveLastModerationEntryFromUser({ guild, userId: user.id, filter });
		if (isNullish(entry)) return;

		// If the entry is recent and the user is banned, it is from a new ban that was faster than this event:
		const isRecent = (entry.createdAt ?? 0) > Date.now() - minutes(1);
		if (isRecent && (await ModerationActions.ban.isActive(guild, user.id))) return;

		await getModeration(guild).complete(entry);
	}

	async #recordUnban({ guild, user }: GuildBan) {
		const settings = await readSettings(guild);
		if (!guild.available || !settings.eventsBanRemove) return;

		const moderation = getModeration(guild);
		await moderation.waitLock();

		if (moderation.checkSimilarEntryHasBeenCreated(TypeVariation.Ban, user.id)) return;
		await moderation.insert(moderation.create({ user, type: TypeVariation.Ban, metadata: TypeMetadata.Undo }));
	}
}
