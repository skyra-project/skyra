import type { ReactionRole, ReadonlyGuildData } from '#lib/database';
import { resolveEmojiId, type EmojiObject, type SerializedEmoji } from '#lib/util/functions/emojis';
import type { Snowflake } from 'discord.js';

/**
 * Finds what a reaction gives. The ones for the message go before the ones for its entire channel.
 */
export function findReactionRole(
	{ reactionRoles }: ReadonlyGuildData,
	channelId: Snowflake,
	messageId: Snowflake,
	emoji: EmojiObject | SerializedEmoji
): ReactionRole | null {
	const emojiId = resolveEmojiId(emoji);
	const entries = reactionRoles.filter((entry) => entry.channel === channelId && resolveEmojiId(entry.emoji) === emojiId);
	return entries.find((entry) => entry.message === messageId) ?? entries.find((entry) => !entry.message) ?? null;
}
