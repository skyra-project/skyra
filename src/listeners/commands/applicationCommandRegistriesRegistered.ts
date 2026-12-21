import { Listener, type Events } from '@sapphire/framework';

/**
 * The framework stores every slash command's name as an alias, replacing the message command that uses it (e.g. `role`,
 * an alias of `roles`). Interactions are routed by ID, so the names are given back to the message commands.
 */
export class UserListener extends Listener<typeof Events.ApplicationCommandRegistriesRegistered> {
	public run() {
		const store = this.container.stores.get('commands');
		for (const command of store.values()) {
			for (const alias of command.aliases) store.aliases.set(alias, command);
		}
	}
}
