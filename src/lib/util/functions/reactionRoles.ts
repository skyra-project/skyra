import type { ReactionRole, ReadonlyGuildData } from '#lib/database';
import { getEmojiString, resolveEmojiId, type EmojiObject, type SerializedEmoji } from '#lib/util/functions/emojis';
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

	// The same emoji can be saved with and without U+FE0F, then the one that was used goes first:
	const serialized = typeof emoji === 'string' ? emoji : getEmojiString(emoji);
	const pick = (entries: readonly ReactionRole[]) => entries.find((entry) => entry.emoji === serialized) ?? entries.at(0);
	return pick(entries.filter((entry) => entry.message === messageId)) ?? pick(entries.filter((entry) => !entry.message)) ?? null;
}
