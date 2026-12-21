import type { Command } from '@sapphire/framework';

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
