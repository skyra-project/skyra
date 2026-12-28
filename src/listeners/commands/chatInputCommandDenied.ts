import { Events, Listener, type ChatInputCommandDeniedPayload, type UserError } from '@sapphire/framework';
import { handleCommandError } from './_chat-input-shared.js';

export class UserListener extends Listener<typeof Events.ChatInputCommandDenied> {
	public run(error: UserError, payload: ChatInputCommandDeniedPayload) {
		return handleCommandError(error, payload);
	}
}
