import type { Events, TaskErrorPayload } from '#lib/types';
import { Listener, UserError } from '@sapphire/framework';
import { isNullish } from '@sapphire/utilities';

export class UserListener extends Listener<Events.TaskError> {
	public run(error: Error, context: TaskErrorPayload) {
		const { id, data } = context.entry;
		const details = [`task ${id}`];
		if (!isNullish(data) && 'caseID' in data) details.push(`case ${data.caseID}`, `guild ${data.guildID}`);
		// The errors from the moderation actions have an identifier instead of a message:
		if (error instanceof UserError) details.push(error.identifier);

		this.container.logger.fatal(`[TASK] ${context.piece.name} (${details.join(', ')})\n${error.stack || error.message}`);
	}
}
