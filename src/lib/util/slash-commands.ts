import { container, type Command } from '@sapphire/framework';
import { TimestampStyles, time } from 'discord.js';

/** The day message commands stop working. */
const MessageCommandRemovalDate = new Date('2027-01-28T12:00:00Z');

export function getMessageCommandRemovalDate(): string {
	return time(MessageCommandRemovalDate, TimestampStyles.LongDate);
}

/**
 * Gets what goes before a message command in examples. The mention itself can't be used, as code blocks show it as an ID.
 */
export function getDisplayPrefix(): string {
	return `@${container.client.user!.username} `;
}

/**
 * Gets the name a command is registered with as a chat input command, which may differ from the piece's name.
 * @returns The registered name, or `null` if the command has no chat input version.
 */
export function getChatInputCommandName(command: Command): string | null {
	// The registry stores both names and IDs:
	for (const nameOrId of command.applicationCommandRegistry.chatInputCommands) {
		if (!/^\d+$/.test(nameOrId)) return nameOrId;
	}

	return null;
}
