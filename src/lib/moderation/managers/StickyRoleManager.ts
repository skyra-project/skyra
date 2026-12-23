import { readSettings, writeSettingsTransaction, type StickyRole } from '#lib/database/settings';
import { isNullish } from '@sapphire/utilities';
import type { Guild } from 'discord.js';

export interface StickyRoleManagerExtraContext {
	author: string;
}

export class StickyRoleManager {
	#guild: Guild;

	public constructor(guild: Guild) {
		this.#guild = guild;
	}

	public async get(userId: string): Promise<readonly string[]> {
		const settings = await readSettings(this.#guild);
		return settings.stickyRoles.find((entry) => entry.user === userId)?.roles ?? [];
	}

	public async has(userId: string, roleId: string): Promise<boolean> {
		const roles = await this.get(userId);
		return roles.includes(roleId);
	}

	/**
	 * Gets the roles that were replaced by another, but the member may still have.
	 */
	public async getReplaced(userId: string, roleId: string): Promise<readonly string[]> {
		const settings = await readSettings(this.#guild);
		const entry = settings.stickyRoles.find((entry) => entry.user === userId);
		return entry ? getReplacedRoles(entry, roleId) : [];
	}

	public async fetch(userId: string): Promise<readonly string[]> {
		// 1.0. If the entry does not exist, return empty array
		const settings = await readSettings(this.#guild);
		const entry = settings.stickyRoles.find((entry) => entry.user === userId);
		if (isNullish(entry)) return [];

		// 2.0. Read the entry and clean the roles:
		const roles = [...this.cleanRoles(entry.roles)];

		// 2.1. If the roles are unchanged (have the same size), return them:
		if (entry.roles.length === roles.length) return entry.roles;

		// 2.2. If the roles are changed and leds to an empty array:
		if (roles.length === 0) {
			// 3.0.a. Then delete the entry from the settings:
			await this.clear(userId);
			return roles;
		}

		// 3.0.b. Make a clone with the userId and the fixed roles array:
		using trx = await writeSettingsTransaction(this.#guild);

		const index = settings.stickyRoles.findIndex((entry) => entry.user === userId);
		if (index === -1) return [];

		const clone: StickyRole = { ...entry, roles };
		await trx.write({ stickyRoles: settings.stickyRoles.with(index, clone) }).submit();

		// 4.0. Return the updated roles:
		return clone.roles;
	}

	public async add(userId: string, roleId: string): Promise<readonly string[]> {
		using trx = await writeSettingsTransaction(this.#guild);

		// 1.0. Get the index for the entry:
		const entries = trx.settings.stickyRoles;
		const index = entries.findIndex((entry) => entry.user === userId);

		// 2.0. If the entry does not exist:
		if (index === -1) {
			// 3.0.a. Proceed to create a new sticky roles entry:
			const entry: StickyRole = { user: userId, roles: [roleId] };
			await trx.write({ stickyRoles: entries.concat(entry) }).submit();

			return entry.roles;
		}

		// 3. Get the entry and append the role:
		const entry = entries[index];
		const roles = [...this.addRole(roleId, entry.roles)];

		// 4. Write the new roles to the settings:
		await trx.write({ stickyRoles: entries.with(index, { ...entry, roles }) }).submit();

		// 5. Return the updated roles:
		return roles;
	}

	public async remove(userId: string, roleId: string): Promise<readonly string[]> {
		using trx = await writeSettingsTransaction(this.#guild);

		const entries = trx.settings.stickyRoles;
		// 1.0. Get the index for the entry:
		const index = entries.findIndex((entry) => entry.user === userId);

		// 1.1. If the index is negative, return empty array, as the entry does not exist:
		if (index === -1) return [];

		// 2.0. Read the previous entry and patch it by removing the role:
		const entry = entries[index];
		const roles = [...this.removeRole(roleId, entry.roles)];

		if (roles.length === 0) {
			// 3.1.a. Then delete the entry from the settings:
			trx.write({ stickyRoles: entries.toSpliced(index, 1) });
		} else {
			// 3.1.b. Otherwise patch it:
			trx.write({ stickyRoles: entries.with(index, { ...entry, roles }) });
		}
		await trx.submit();

		// 4.0. Return the updated roles:
		return entry.roles;
	}

	/**
	 * Removes all the sticky roles from a user.
	 * @param userId The ID of the user to remove the roles from.
	 * @param assert Called with the roles that are about to be removed, it may throw to keep them.
	 */
	public async clear(userId: string, assert?: (roles: readonly string[]) => void): Promise<readonly string[]> {
		using trx = await writeSettingsTransaction(this.#guild);

		// 1.0. Get the index for the entry:
		const entries = trx.settings.stickyRoles;
		const index = entries.findIndex((entry) => entry.user === userId);

		// 1.1. If the index is negative, return empty array, as the entry does not exist:
		if (index === -1) return [];

		// 2.0. Read the previous entry:
		const entry = entries[index];
		assert?.(entry.roles);

		// 3.0. Remove the entry from the settings:
		await trx.write({ stickyRoles: entries.toSpliced(index, 1) }).submit();

		// 4.0. Return the previous roles:
		return entry.roles;
	}

	private *addRole(roleId: string, roleIds: readonly string[]) {
		const emitted = new Set<string>();
		for (const role of this.cleanRoles(roleIds)) {
			if (emitted.has(role)) continue;

			emitted.add(role);
			yield role;
		}

		if (!emitted.has(roleId)) yield roleId;
	}

	private *removeRole(roleId: string, roleIds: readonly string[]) {
		const emitted = new Set<string>();
		for (const role of this.cleanRoles(roleIds)) {
			if (role === roleId) continue;
			if (emitted.has(role)) continue;

			emitted.add(role);
			yield role;
		}
	}

	private *cleanRoles(roleIds: readonly string[]) {
		const { roles } = this.#guild;
		for (const roleId of roleIds) {
			if (roles.cache.has(roleId)) yield roleId;
		}
	}
}

export function getReplacedRoles(entry: StickyRole, roleId: string): string[] {
	const replaced = entry.replaced?.filter(({ to }) => to === roleId) ?? [];
	// They may have been given again for something else:
	return replaced.map(({ from }) => from).filter((id) => !entry.roles.includes(id));
}
