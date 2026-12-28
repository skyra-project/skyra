import { readSettings, writeSettings, writeSettingsTransaction, type ReadonlyGuildData, type StickyRole } from '#lib/database';
import { getT } from '#lib/i18n';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { ModerationAction } from '#lib/moderation/actions/base/ModerationAction';
import { getReplacedRoles, withoutReplacedRoles } from '#lib/moderation/managers/StickyRoleManager';
import type { GuildMessage } from '#lib/types';
import { PermissionsBits } from '#utils/bits';
import { isUnknownChannel, resolveOnErrorCodes } from '#utils/common';
import { getCodeStyle, getModeration, getStickyRoles, promptConfirmation } from '#utils/functions';
import type { TypeVariation } from '#utils/moderationConstants';
import { AsyncQueue } from '@sapphire/async-queue';
import { GuildLimits, isCategoryChannel, isThreadChannel, isVoiceBasedChannel } from '@sapphire/discord.js-utilities';
import { UserError, container, type Awaitable } from '@sapphire/framework';
import type { TFunction } from '@sapphire/plugin-i18next';
import { isNullish } from '@sapphire/utilities';
import {
	Collection,
	DiscordAPIError,
	Guild,
	GuildMember,
	HTTPError,
	PermissionFlagsBits,
	RESTJSONErrorCodes,
	Role,
	inlineCode,
	roleMention,
	type NonThreadGuildBasedChannel,
	type PermissionOverwriteOptions,
	type RoleData,
	type RoleResolvable,
	type Snowflake,
	type User
} from 'discord.js';

const Root = LanguageKeys.Commands.Moderation;

interface Overrides {
	bitfield: bigint;
	array: readonly (keyof typeof PermissionFlagsBits)[];
	options: PermissionOverwriteOptions;
}

export abstract class RoleModerationAction<ContextType = never, Type extends TypeVariation = TypeVariation> extends ModerationAction<
	ContextType,
	Type
> {
	/**
	 * Represents the key of a role used in a moderation action.
	 */
	public readonly roleKey: RoleModerationAction.RoleKey;

	/**
	 * Indicates whether the existing roles should be replaced.
	 */
	protected readonly replace: boolean;

	/**
	 * Represents the data of a role for setup purposes.
	 */
	protected readonly roleData: RoleData;

	/**
	 * The representation of the role overrides for text-based channels.
	 */
	protected readonly roleOverridesText: Overrides;
	/**
	 * The representation of the role overrides for voice-based channels.
	 */
	protected readonly roleOverridesVoice: Overrides;
	/**
	 * The representation of the role overrides for generic and mixed channels.
	 */
	protected readonly roleOverridesMerged: Overrides;

	public constructor(options: RoleModerationAction.ConstructorOptions<Type>) {
		super({ isUndoActionAvailable: true, ...options });
		this.replace = options.replace ?? false;

		this.roleKey = options.roleKey;
		this.roleData = options.roleData;

		this.roleOverridesText = this.#resolveOverrides(options.roleOverridesText ?? 0n);
		this.roleOverridesVoice = this.#resolveOverrides(options.roleOverridesVoice ?? 0n);
		this.roleOverridesMerged = this.#resolveOverrides(this.roleOverridesText.bitfield | this.roleOverridesVoice.bitfield);
	}

	public override async isActive(guild: Guild, userId: Snowflake) {
		const settings = await readSettings(guild);
		const roleId = settings[this.roleKey];
		if (isNullish(roleId)) return false;

		const member = await resolveOnErrorCodes(guild.members.fetch(userId), RESTJSONErrorCodes.UnknownMember);
		if (isNullish(member)) return false;

		const replaced = await getStickyRoles(guild).getReplaced(userId, roleId);
		return member.roles.cache.hasAny(roleId, ...replaced);
	}

	/**
	 * Sets up the role moderation action.
	 *
	 * @param message - The guild message that triggered the setup.
	 * @param guild - The guild where the setup is being performed.
	 * @returns What to tell about the channels that could not be updated, or `null` if there are none.
	 * @throws {UserError} If a mute role already exists or if there are too many roles in the guild.
	 */
	public async setup(message: GuildMessage) {
		const { guild } = message;
		const role = await this.createRole(guild, message.author);

		const settings = await readSettings(guild);
		const t = getT(settings.language);
		const manageableChannelCount = guild.channels.cache.reduce(
			(acc, channel) => (!isThreadChannel(channel) && channel.manageable ? acc + 1 : acc),
			0
		);
		const permissions = this.roleOverridesMerged.array.map((key) => inlineCode(t(`permissions:${key}`)));
		const content = t(Root.ActionSharedRoleSetupAsk, { role: role.name, channels: manageableChannelCount, permissions });
		if (await promptConfirmation(message, content)) {
			const skipped = await this.updateChannelsOverrides(guild, role);
			if (skipped.length > 0) return this.formatSkippedChannels(t, role, skipped);
		}

		return null;
	}

	/**
	 * Formats the channels that {@linkcode updateChannelsOverrides} could not update.
	 *
	 * @param t - The translation function to use.
	 * @param role - The role that the channels could not be updated for.
	 * @param skipped - The channels that could not be updated.
	 */
	public formatSkippedChannels(t: TFunction, role: Role, skipped: readonly NonThreadGuildBasedChannel[]) {
		const channels: string[] = skipped.slice(0, 20).map((channel) => channel.toString());
		if (skipped.length > 20) channels.push(t(Root.SetupRestrictionRoleSkippedMore, { count: skipped.length - 20 }));
		return t(Root.SetupRestrictionRoleSkipped, { role: role.toString(), channels });
	}

	/**
	 * Creates the role for this action and stores it in the guild's settings.
	 *
	 * @param guild - The guild to create the role at.
	 * @param author - The user who authorized the creation.
	 * @returns The created role.
	 * @throws {UserError} If the role already exists or if there are too many roles in the guild.
	 */
	public async createRole(guild: Guild, author: User): Promise<Role> {
		const settings = await readSettings(guild);
		const roleId = settings[this.roleKey];
		if (roleId && guild.roles.cache.has(roleId)) throw new UserError({ identifier: Root.ActionSetupMuteExists });
		if (guild.roles.cache.size >= GuildLimits.MaximumRoles) throw new UserError({ identifier: Root.ActionSetupTooManyRoles });

		const role = await guild.roles.create({
			...this.roleData,
			reason: `[Role Setup] Authorized by ${author.username} (${author.id}).`
		});
		using trx = await writeSettingsTransaction(guild);
		await trx.write({ [this.roleKey]: role.id }).submit();

		return role;
	}

	/**
	 * Changes the role for this action, moving the members that have the previous one to it. Undoing the action only looks
	 * at the configured role, so they would keep the previous one forever otherwise.
	 *
	 * The members that could not be moved are remembered, so using the same role again retries them.
	 *
	 * @param guild - The guild to change the role at.
	 * @param role - The new role.
	 * @param author - The user who authorized the change.
	 * @param skipped - The channels that {@linkcode updateChannelsOverrides} could not update for the new role.
	 * @returns The number of members that could not be moved.
	 * @throws {UserError} If another action uses the new role, if the previous one is in use and shared with another action, as
	 * it is unknown which one applied it, or if the previous one restricts any of the skipped channels.
	 */
	public replaceRole(guild: Guild, role: Role, author: User, skipped: readonly NonThreadGuildBasedChannel[]): Promise<number> {
		return this.#runInQueue(guild, () => this.#replaceRole(guild, role, author, skipped));
	}

	/**
	 * Ensures {@linkcode replaceRole} would accept the role, for callers with work to do before replacing it.
	 *
	 * @param settings - The guild's settings.
	 * @param role - The role that will replace the configured one.
	 */
	public assertReplaceableRole(settings: ReadonlyGuildData, role: Role) {
		const previousId = settings[this.roleKey];
		if (previousId === role.id) return;

		// Otherwise members would get both restrictions, and lifting one would lift both:
		if (this.#isUsedByOthers(settings, role.id)) {
			throw new UserError({ identifier: Root.SetupRestrictionRoleInUse, context: { role: role.toString() } });
		}

		// Every role action adds a sticky role, and removes it when undone:
		if (isNullish(previousId)) return;
		if (this.#getRestrictedUserIds(settings, previousId).length > 0) this.#assertNotShared(settings, previousId);
	}

	/**
	 * Updates the channel overrides for a given guild and role.
	 *
	 * This method iterates through all the channels in the guild, excluding threads, and updates the channel overrides
	 * for the specified role if the bot has the necessary permissions.
	 *
	 * @param guild - The guild where the channels are located.
	 * @param role - The role for which the channel overrides should be updated.
	 * @returns The channels that could not be updated.
	 */
	public async updateChannelsOverrides(guild: Guild, role: Role) {
		const skipped: NonThreadGuildBasedChannel[] = [];
		const channels = guild.channels.cache.values();
		for (const channel of channels) {
			// Skip threads:
			if (isThreadChannel(channel)) continue;

			// Skip the channels that this action has nothing to deny in, e.g. a voice restriction in a text channel:
			if (this.#getChannelOverrides(channel).bitfield === 0n) continue;

			// Skip if the bot can't manage the channel:
			if (!channel.manageable) {
				skipped.push(channel);
				continue;
			}

			// Update the channel overrides:
			try {
				await this.updateChannelOverrides(channel, role);
			} catch (error) {
				// The channel may deny Manage Roles to Skyra, or have a permission she lacks:
				if (!(error instanceof DiscordAPIError) || error.status >= 500) throw error;
				// The channel was deleted meanwhile:
				if (isUnknownChannel(error)) continue;
				container.logger.warn(this.logPrefix, `Could not update the channel ${channel.id} for ${role.id}:`, error.message);
				skipped.push(channel);
			}
		}

		return skipped;
	}

	/**
	 * Updates the channel overrides for a given role.
	 *
	 * @param channel - The channel to update the overrides for.
	 * @param role - The role to update the overrides with.
	 */
	public async updateChannelOverrides(channel: NonThreadGuildBasedChannel, role: Role) {
		await channel.permissionOverwrites.edit(role, this.#getChannelOverrides(channel).options);
	}

	protected override handleApplyPre(
		guild: Guild,
		entry: ModerationAction.Entry<Type>,
		data: ModerationAction.Data<ContextType>
	): Awaitable<unknown>;

	protected override handleApplyPre(guild: Guild, entry: ModerationAction.Entry<Type>) {
		return this.#runChange(guild, () => this.#handleApplyPre(guild, entry));
	}

	protected override handleUndoPre(guild: Guild, entry: ModerationAction.Entry<Type>, data: ModerationAction.Data<ContextType>): Awaitable<unknown>;

	protected override handleUndoPre(guild: Guild, entry: ModerationAction.Entry<Type>) {
		return this.#runChange(guild, () => this.#handleUndoPre(guild, entry));
	}

	async #handleApplyPre(guild: Guild, entry: ModerationAction.Entry<Type>) {
		const member = await this.#fetchMember(guild, entry);
		const role = await this.#fetchRole(guild);

		const me = await guild.members.fetchMe();
		if (!me.permissions.has(PermissionFlagsBits.ManageRoles)) {
			throw new UserError({ identifier: Root.ActionCannotManageRoles });
		}

		const { position } = me.roles.highest;
		if (role.position >= position) {
			throw new UserError({ identifier: Root.ActionRoleHigherPosition });
		}

		await getStickyRoles(guild).add(entry.userId, role.id);

		const reason = await this.getReason(guild, entry.reason);
		const data = this.replace
			? await this.#handleApplyPreRolesReplace(member, role, reason, position)
			: await this.#handleApplyPreRolesAdd(member, role, reason);
		Reflect.set(entry, 'extraData' satisfies keyof typeof entry, data);
	}

	async #handleUndoPre(guild: Guild, entry: ModerationAction.Entry<Type>) {
		const member = await this.#fetchMember(guild, entry);
		const role = await this.#fetchRole(guild);

		const me = await guild.members.fetchMe();
		if (!me.permissions.has(PermissionFlagsBits.ManageRoles)) {
			throw new UserError({ identifier: Root.ActionCannotManageRoles });
		}

		const { position } = me.roles.highest;
		const stickyRoles = getStickyRoles(guild);
		const replaced = (await stickyRoles.getReplaced(entry.userId, role.id))
			.map((id) => member.roles.cache.get(id))
			.filter((role) => !isNullish(role));
		if ([role, ...replaced].some((role) => role.position >= position)) {
			throw new UserError({ identifier: Root.ActionRoleHigherPosition });
		}

		const reason = await this.getReason(guild, entry.reason, true);
		if (this.replace) {
			await this.#handleUndoPreRolesReplace(member, role, reason, position);
		} else {
			await this.#handleUndoPreRolesRemove(member, [role, ...replaced], reason);
		}

		// If Discord refused the change, the member must still be known as restricted, to try again:
		await stickyRoles.remove(entry.userId, role.id);
	}

	/**
	 * Handles the roles replace operation for a given member.
	 *
	 * This method extracts the roles from the member, adds the specified role, and updates the member's roles with the
	 * new set of roles.
	 *
	 * @param member - The guild member to apply the operation to.
	 * @param role - The role to add to the member.
	 * @param reason - The reason for applying the operation.
	 * @param position - The position of the role in the hierarchy.
	 * @returns An array of removed roles.
	 */
	async #handleApplyPreRolesReplace(member: GuildMember, role: Role, reason: string, position: number) {
		const { keepRoles, removedRoles } = this.#extractRoles(member, position);
		keepRoles.add(role.id);

		await member.edit({ roles: [...keepRoles], reason });
		return [...removedRoles];
	}

	/**
	 * Handles the apply action for adding the action role to a member.
	 *
	 * @param member - The guild member to apply the roles to.
	 * @param role - The role to add to the member.
	 * @param reason - The reason for adding the role.
	 * @returns A Promise that resolves to `null` when the role addition is complete.
	 */
	async #handleApplyPreRolesAdd(member: GuildMember, role: Role, reason: string) {
		await member.roles.add(role, reason);
		return null;
	}

	/**
	 * Handles the undo operation for replacing pre-existing roles for a member.
	 *
	 * - If there is no previous moderation entry for the member, the specified role will be removed.
	 * - If there is a previous moderation entry, the pre-existing roles that are not managed and have a position
	 * lower than the specified position will be restored for the member.
	 *
	 * @param member - The guild member to handle the undo operation for.
	 * @param role - The role to remove if there is no previous moderation entry.
	 * @param reason - The reason for the undo operation.
	 * @param position - The position of the role that triggered the moderation action.
	 */
	async #handleUndoPreRolesReplace(member: GuildMember, role: Role, reason: string, position: number) {
		const { guild } = member;
		const entry = await this.completeLastModerationEntryFromUser({ guild, userId: member.id });
		if (isNullish(entry)) {
			await member.roles.remove(role, reason);
			return;
		}

		const roles = new Set(member.roles.cache.keys());
		for (const roleId of Array.isArray(entry.extraData) ? entry.extraData : []) {
			const role = member.guild.roles.cache.get(roleId);
			// Add the ids that are:
			// - In the cache.
			// - Lower than Skyra's hierarchy position.
			if (!isNullish(role) && !role.managed && role.position < position) roles.add(roleId);
		}

		// Remove the action role from the set:
		roles.delete(role.id);

		await member.edit({ roles: [...roles], reason });
	}

	/**
	 * Handles the undo action for removing the action role from a member.
	 *
	 * @param member - The guild member to remove the role from.
	 * @param roles - The role to remove, and the ones it replaced.
	 * @param reason - The reason for removing the role.
	 */
	async #handleUndoPreRolesRemove(member: GuildMember, roles: readonly RoleResolvable[], reason: string) {
		// Remove one role at a time, as setting the whole list would undo any other change made meanwhile:
		for (const role of roles) await member.roles.remove(role, reason);
	}

	/**
	 * Retrieves the channel overrides for the given channel.
	 * If the channel is a category channel, it returns the merged role overrides options.
	 * If the channel is both a text-based and voice-based channel, it returns the merged role overrides options.
	 * If the channel is a text-based channel, it returns the text-based role overrides options.
	 * If the channel is a voice-based channel, it returns the voice-based role overrides options.
	 *
	 * @param channel - The channel to retrieve the overrides for.
	 * @returns The channel overrides.
	 */
	#getChannelOverrides(channel: NonThreadGuildBasedChannel) {
		if (isCategoryChannel(channel)) return this.roleOverridesMerged;

		// Forums and media channels have no messages of their own, but their posts use these permissions. Stage channels have a
		// text chat too, which `isTextBasedChannel` leaves out:
		const isText = channel.isTextBased() || channel.isThreadOnly();
		const isVoice = isVoiceBasedChannel(channel);
		if (isText && isVoice) return this.roleOverridesMerged;
		return isText ? this.roleOverridesText : this.roleOverridesVoice;
	}

	/**
	 * Resolves the overrides for the given bitfield.
	 *
	 * @param bitfield - The bitfield to resolve overrides for.
	 * @returns The resolved overrides object.
	 */
	#resolveOverrides(bitfield: bigint): Overrides {
		const array = PermissionsBits.toArray(bitfield);
		const options = Object.fromEntries(array.map((key) => [key, false]));
		return { bitfield, array, options };
	}

	/**
	 * Fetches the member from the guild using the provided options.
	 *
	 * @remarks
	 * If the member is not found, a {@link UserError} with the identifier {@link Root.ActionRequiredMember} is thrown.
	 * Otherwise, the error is re-thrown.
	 *
	 * @param guild The guild to fetch the member from.
	 * @param entry The entry containing the user ID.
	 * @returns A Promise that resolves to the fetched member.
	 */
	async #fetchMember(guild: Guild, entry: ModerationAction.Entry<Type>) {
		try {
			return await guild.members.fetch(entry.userId);
		} catch (error) {
			this.#handleFetchMemberError(error as Error);
		}
	}

	#handleFetchMemberError(error: Error): never {
		if (error instanceof DiscordAPIError) this.#handleFetchMemberDiscordError(error);
		if (error instanceof HTTPError) this.#handleFetchMemberHttpError(error);
		throw error;
	}

	#handleFetchMemberDiscordError(error: DiscordAPIError): never {
		if (error.code === RESTJSONErrorCodes.UnknownMember) {
			throw new UserError({ identifier: Root.ActionRequiredMember });
		}

		throw error;
	}

	#handleFetchMemberHttpError(error: HTTPError): never {
		container.logger.error(this.logPrefix, getCodeStyle(error.status), error.url);
		throw error;
	}

	/**
	 * Fetches the role associated with this moderation action from the guild.
	 * Throws an error if the role is not configured, doesn't exist, or is a managed role.
	 *
	 * @param guild - The guild to fetch the role from.
	 * @returns The fetched role.
	 * @throws If the role is not configured or if it is a managed role.
	 */
	async #fetchRole(guild: Guild) {
		const settings = await readSettings(guild);
		const roleId = settings[this.roleKey];
		if (isNullish(roleId)) throw new UserError({ identifier: Root.ActionRoleNotConfigured });

		const role = guild.roles.cache.get(roleId);
		if (isNullish(role)) {
			await writeSettings(guild, { [this.roleKey]: null });
			throw new UserError({ identifier: Root.ActionRoleNotConfigured });
		}

		if (role.managed) {
			throw new UserError({ identifier: Root.ActionRoleManaged });
		}

		return role;
	}

	/**
	 * Runs a change to a member. Actions that replace the roles must not wait: their role can't be changed, and a second one
	 * would find the roles the first one took gone, and save nothing to give back.
	 */
	#runChange<T>(guild: Guild, callback: () => Promise<T>): Promise<T> {
		return this.replace ? callback() : this.#runInQueue(guild, callback);
	}

	/**
	 * Runs a change to a guild's restriction roles or their members. They run one at a time, otherwise a member could get
	 * the previous role while the others are moved to the new one.
	 */
	async #runInQueue<T>(guild: Guild, callback: () => Promise<T>): Promise<T> {
		const queue = RoleQueues.ensure(guild.id, () => new AsyncQueue());
		await queue.wait();
		try {
			return await callback();
		} finally {
			queue.shift();
			if (queue.remaining === 0) RoleQueues.delete(guild.id);
		}
	}

	#getRestrictedUserIds(settings: ReadonlyGuildData, roleId: Snowflake | null) {
		if (isNullish(roleId)) return [];
		return settings.stickyRoles.filter((entry) => entry.roles.includes(roleId)).map((entry) => entry.user);
	}

	#isUsedByOthers(settings: ReadonlyGuildData, roleId: Snowflake) {
		return RoleKeys.some((key) => key !== this.roleKey && settings[key] === roleId);
	}

	#assertNotShared(settings: ReadonlyGuildData, roleId: Snowflake) {
		if (this.#isUsedByOthers(settings, roleId)) throw new UserError({ identifier: Root.SetupRestrictionRoleShared });
	}

	/**
	 * Ensures that the new role restricts at least as much as the previous one in the channels that could not be updated.
	 */
	#assertKeepsOverrides(previousId: Snowflake, role: Role, skipped: readonly NonThreadGuildBasedChannel[]) {
		const channels = skipped.filter((channel) => {
			const { cache } = channel.permissionOverwrites;
			const previous = cache.get(previousId)?.deny.bitfield ?? 0n;
			const current = cache.get(role.id)?.deny.bitfield ?? 0n;
			return (previous & ~current & this.roleOverridesMerged.bitfield) !== 0n;
		});
		if (channels.length === 0) return;

		throw new UserError({
			identifier: Root.SetupRestrictionRoleChannels,
			context: {
				previous: roleMention(previousId),
				role: role.toString(),
				channels: channels.slice(0, 20).map((channel) => channel.toString())
			}
		});
	}

	async #replaceRole(guild: Guild, role: Role, author: User, skipped: readonly NonThreadGuildBasedChannel[]): Promise<number> {
		const pending = await this.#replaceRoleSettings(guild, role, skipped);
		if (pending.size === 0) return 0;

		// The mutes took the previous role from the restricted members, so they must give back the new one:
		await getModeration(guild).replaceMuteRoles(pending, role.id);

		const moved = new Set<Snowflake>();
		const reason = `[Role Setup] Authorized by ${author.username} (${author.id}).`;
		let failed = 0;
		for (const [userId, previousIds] of pending) {
			try {
				const member = await resolveOnErrorCodes(guild.members.fetch(userId), RESTJSONErrorCodes.UnknownMember);
				// Members who left get the new role when they join back. If a previous role was deleted, the others need the new
				// one too. If it still exists, somebody took it from them by hand:
				const isDeleted = previousIds.some((id) => !guild.roles.cache.has(id));
				if (member && (isDeleted || member.roles.cache.hasAny(...previousIds))) {
					// The sticky role may have been removed since the settings were changed:
					if (await getStickyRoles(guild).has(userId, role.id)) await member.roles.add(role.id, reason);
					// Change one role at a time, as setting the whole list would undo any other change made meanwhile:
					for (const previousId of previousIds) {
						if (guild.roles.cache.has(previousId)) await member.roles.remove(previousId, reason);
					}
				}

				moved.add(userId);
			} catch (error) {
				container.logger.error(this.logPrefix, `Could not replace the roles ${previousIds.join(', ')} of ${userId}:`, error);
				failed++;
			}
		}

		await this.#forgetReplacedRoles(guild, role, moved);
		return failed;
	}

	/**
	 * Replaces the configured role, and the sticky roles of the members it was applied to, in a single write.
	 *
	 * @returns The users that may still have a previous role, with those roles.
	 */
	async #replaceRoleSettings(guild: Guild, role: Role, skipped: readonly NonThreadGuildBasedChannel[]) {
		using trx = await writeSettingsTransaction(guild);

		const { settings } = trx;
		const previousId = settings[this.roleKey];
		this.assertReplaceableRole(settings, role);
		if (!isNullish(previousId) && previousId !== role.id) {
			this.#assertKeepsOverrides(previousId, role, skipped);

			const stickyRoles = settings.stickyRoles.map((entry) => replaceStickyRole(entry, previousId, role.id));
			await trx.write({ [this.roleKey]: role.id, stickyRoles }).submit();
		} else if (isNullish(previousId)) {
			await trx.write({ [this.roleKey]: role.id }).submit();
		}

		// This includes the ones left by a previous run that failed or did not finish:
		const pending = new Map<Snowflake, readonly Snowflake[]>();
		for (const entry of trx.settings.stickyRoles) {
			const roleIds = entry.roles.includes(role.id) ? getReplacedRoles(entry, role.id) : [];
			if (roleIds.length > 0) pending.set(entry.user, roleIds);
		}

		return pending;
	}

	async #forgetReplacedRoles(guild: Guild, role: Role, userIds: ReadonlySet<Snowflake>) {
		if (userIds.size === 0) return;

		using trx = await writeSettingsTransaction(guild);
		const stickyRoles = trx.settings.stickyRoles.map((entry) => {
			return userIds.has(entry.user) ? withoutReplacedRoles(entry, role.id) : entry;
		});
		await trx.write({ stickyRoles }).submit();
	}

	#extractRoles(member: GuildMember, highestPosition: number) {
		const keepRoles = new Set<Snowflake>();
		const removedRoles = new Set<Snowflake>();

		// Iterate over all the member's roles.
		for (const [id, role] of member.roles.cache.entries()) {
			// Managed roles cannot be removed.
			if (role.managed) keepRoles.add(id);
			// Roles with higher hierarchy position cannot be removed.
			else if (role.position >= highestPosition) keepRoles.add(id);
			// Else it is fine to remove the role.
			else removedRoles.add(id);
		}

		return { keepRoles, removedRoles };
	}
}

export namespace RoleModerationAction {
	export interface ConstructorOptions<Type extends TypeVariation = TypeVariation>
		extends Omit<ModerationAction.ConstructorOptions<Type>, 'isUndoActionAvailable'> {
		replace?: boolean;
		roleKey: RoleKey;
		roleData: RoleData;
		roleOverridesText: bigint | null;
		roleOverridesVoice: bigint | null;
	}

	export type Options<Type extends TypeVariation = TypeVariation> = ModerationAction.Options<Type>;
	export type PartialOptions<Type extends TypeVariation = TypeVariation> = ModerationAction.PartialOptions<Type>;

	export type Data = ModerationAction.Data;

	export const enum RoleKey {
		All = 'rolesMuted',
		Reaction = 'rolesRestrictedReaction',
		Embed = 'rolesRestrictedEmbed',
		Emoji = 'rolesRestrictedEmoji',
		Attachment = 'rolesRestrictedAttachment',
		Voice = 'rolesRestrictedVoice'
	}
}

const RoleKeys = [
	RoleModerationAction.RoleKey.All,
	RoleModerationAction.RoleKey.Reaction,
	RoleModerationAction.RoleKey.Embed,
	RoleModerationAction.RoleKey.Emoji,
	RoleModerationAction.RoleKey.Attachment,
	RoleModerationAction.RoleKey.Voice
] as const;

const RoleQueues = new Collection<Snowflake, AsyncQueue>();

function replaceStickyRole(entry: StickyRole, from: Snowflake, to: Snowflake): StickyRole {
	if (!entry.roles.includes(from)) return entry;

	// If the member still has an even older role, it is now replaced by the new one too:
	const replaced = [
		...(entry.replaced ?? []).map((replacement) => (replacement.to === from ? { from: replacement.from, to } : replacement)),
		{ from, to }
	].filter((replacement) => replacement.from !== replacement.to);
	return { user: entry.user, roles: [...new Set(entry.roles.map((id) => (id === from ? to : id)))], replaced };
}
