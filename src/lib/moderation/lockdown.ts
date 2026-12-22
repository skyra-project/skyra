import type { ScheduleEntry } from '#lib/schedule';
import { PermissionsBits } from '#utils/bits';
import { AsyncQueue } from '@sapphire/async-queue';
import { Prisma } from '@prisma/client';
import { container } from '@sapphire/framework';
import { isNullish } from '@sapphire/utilities';
import {
	ChannelType,
	PermissionFlagsBits,
	Role,
	type AnyThreadChannel,
	type Guild,
	type GuildBasedChannel,
	type GuildMember,
	type Snowflake
} from 'discord.js';

const TextPermissions =
	PermissionFlagsBits.SendMessages |
	PermissionFlagsBits.SendMessagesInThreads |
	PermissionFlagsBits.CreatePublicThreads |
	PermissionFlagsBits.CreatePrivateThreads;

/** The permissions removed from a role when the entire server is locked. */
export const GuildLockdownPermissions = PermissionFlagsBits.SendMessages | PermissionFlagsBits.SendMessagesInThreads;

/**
 * When the lockdowns without a duration end. They are stored as well, because unlocking needs to know which permissions
 * the role had before.
 */
export const LockdownNever = new Date('9999-01-01T00:00:00Z');

export enum LockdownType {
	Guild,
	Channel,
	Thread
}

export type LockdownThreadChannel = AnyThreadChannel;
export type LockdownChannel = Exclude<GuildBasedChannel, LockdownThreadChannel>;

interface BaseLockdownData<Type extends LockdownType> {
	type: Type;
	guildId: Snowflake;
	/** The user who started the lockdown. */
	userId: Snowflake;
}

export interface LockdownGuildData extends BaseLockdownData<LockdownType.Guild> {
	roleId: Snowflake;
	/** The permissions the role had, out of the ones the lockdown removes. */
	permissionsOriginal: number;
}

export interface LockdownChannelData extends BaseLockdownData<LockdownType.Channel> {
	channelId: Snowflake;
	roleId: Snowflake;
	/** The permissions the lockdown denied. */
	permissionsApplied: number;
	/** The permissions the channel allowed the role, out of the applied ones. */
	permissionsOriginalAllow: number;
	/** The permissions the channel denied the role, out of the applied ones. */
	permissionsOriginalDeny: number;
	/** Whether Skyra gave itself access to the channel, to be able to unlock it. */
	grantedAccess: boolean;
}

export interface LockdownThreadData extends BaseLockdownData<LockdownType.Thread> {
	channelId: Snowflake;
}

export type LockdownData = LockdownGuildData | LockdownChannelData | LockdownThreadData;

type LockdownEntry<Data extends LockdownData> = ScheduleEntry<'moderationEndLockdown'> & { data: Data };

const queues = new Map<Snowflake, AsyncQueue>();

/**
 * Runs one lockdown operation at a time in each server, with the target's current permissions. The cache can't be relied
 * on for that, as it only changes once Discord sends an event about the previous operation.
 * @param target The channel to refresh, or the role if the entire server is locked or unlocked.
 */
export async function runLockdownOperation<T>(
	guild: Guild,
	target: LockdownChannel | LockdownThreadChannel | Role,
	cb: () => Promise<T>
): Promise<T> {
	let queue = queues.get(guild.id);
	if (!queue) queues.set(guild.id, (queue = new AsyncQueue()));

	await queue.wait();
	try {
		if (target instanceof Role) {
			await guild.roles.fetch(target.id, { force: true });
		} else {
			await guild.members.fetchMe();
			if (target.viewable) await guild.channels.fetch(target.id, { force: true });
		}

		return await cb();
	} finally {
		queue.shift();
		if (queue.remaining === 0) queues.delete(guild.id);
	}
}

/**
 * Deletes a stored lockdown, which may already be gone if its time just ran out.
 */
export async function deleteLockdown(entry: LockdownEntry<LockdownData> | null) {
	try {
		await entry?.delete();
	} catch (error) {
		if (!(error instanceof Prisma.PrismaClientKnownRequestError) || error.code !== 'P2025') throw error;
	}
}

export function findGuildLockdown(role: Role) {
	return findLockdown<LockdownGuildData>((data) => data.type === LockdownType.Guild && data.roleId === role.id);
}

export function findChannelLockdown(channel: LockdownChannel, role: Role) {
	return findLockdown<LockdownChannelData>(
		(data) => data.type === LockdownType.Channel && data.channelId === channel.id && data.roleId === role.id
	);
}

export function findThreadLockdown(channel: LockdownThreadChannel) {
	return findLockdown<LockdownThreadData>((data) => data.type === LockdownType.Thread && data.channelId === channel.id);
}

/**
 * Gets the permissions a lockdown denies in a channel.
 */
export function getChannelLockdownPermissions(channel: LockdownChannel) {
	return channel.isVoiceBased() || channel.type === ChannelType.GuildCategory ? TextPermissions | PermissionFlagsBits.Connect : TextPermissions;
}

/**
 * Gets the permissions the members with a role have in a channel, including what they get from `@everyone`.
 */
export function getEffectivePermissions(channel: LockdownChannel, role: Role) {
	const { everyone } = role.guild.roles;
	let bits = everyone.permissions.bitfield | role.permissions.bitfield;
	for (const id of new Set([everyone.id, role.id])) {
		const overwrite = channel.permissionOverwrites.cache.get(id);
		if (overwrite) bits = (bits & ~overwrite.deny.bitfield) | overwrite.allow.bitfield;
	}
	return bits;
}

/**
 * Stores a lockdown, then runs `apply`. It is stored first so that a lockdown can always be undone.
 */
async function startLockdown(
	data: LockdownData,
	duration: number | null,
	previous: LockdownEntry<LockdownData> | null,
	apply: () => Promise<unknown>
) {
	const time = isNullish(duration) ? LockdownNever : Date.now() + duration;
	const entry = await container.schedule.add('moderationEndLockdown', time, { data });
	try {
		await apply();
	} catch (error) {
		await deleteLockdown(entry);
		throw error;
	}
	await deleteLockdown(previous);
}

export async function lockGuild(role: Role, userId: Snowflake, duration: number | null, reason: string) {
	const previous = findGuildLockdown(role);
	const permissions = role.permissions.bitfield;
	const data: LockdownGuildData = {
		type: LockdownType.Guild,
		guildId: role.guild.id,
		userId,
		roleId: role.id,
		permissionsOriginal: Number((permissions & GuildLockdownPermissions) | BigInt(previous?.data.permissionsOriginal ?? 0))
	};

	await startLockdown(data, duration, previous, () => role.setPermissions(permissions & ~GuildLockdownPermissions, reason));
}

/**
 * Denies a role the `applied` permissions in a channel.
 */
export async function lockChannel(
	channel: LockdownChannel,
	role: Role,
	me: GuildMember,
	applied: bigint,
	userId: Snowflake,
	duration: number | null,
	reason: string
) {
	const previous = findChannelLockdown(channel, role);
	const tracked = applied | BigInt(previous?.data.permissionsApplied ?? 0);

	const overwrite = channel.permissionOverwrites.cache.get(role.id);
	const allow = (overwrite?.allow.bitfield ?? 0n) & tracked;
	const deny = (overwrite?.deny.bitfield ?? 0n) & tracked;

	// If somebody undid part of an earlier lockdown by hand, keep what is known about the rest:
	const ours = previous ? deny & BigInt(previous.data.permissionsApplied) & ~BigInt(previous.data.permissionsOriginalDeny) : 0n;

	const grantAccess = losesAccess(channel, role, me, applied);
	const data: LockdownChannelData = {
		type: LockdownType.Channel,
		guildId: channel.guild.id,
		userId,
		channelId: channel.id,
		roleId: role.id,
		permissionsApplied: Number(tracked),
		permissionsOriginalAllow: Number(allow | (previous ? ours & BigInt(previous.data.permissionsOriginalAllow) : 0n)),
		permissionsOriginalDeny: Number(deny & ~ours),
		grantedAccess: grantAccess || (previous?.data.grantedAccess ?? false)
	};

	await startLockdown(data, duration, previous, async () => {
		if (grantAccess) await channel.permissionOverwrites.edit(me, { Connect: true }, { reason });
		try {
			await channel.permissionOverwrites.edit(role, toOverwriteOptions(applied, 0n, applied), { reason });
		} catch (error) {
			if (grantAccess) await revokeAccess(channel, me, reason).catch(() => null);
			throw error;
		}
	});
}

export async function lockThread(channel: LockdownThreadChannel, userId: Snowflake, duration: number | null, reason: string) {
	const data: LockdownThreadData = { type: LockdownType.Thread, guildId: channel.guild.id, userId, channelId: channel.id };
	await startLockdown(data, duration, findThreadLockdown(channel), () => setThreadLocked(channel, true, reason));
}

/**
 * Gives a role the permissions it had before the server was locked.
 * @returns Whether there was anything to give back.
 */
export async function unlockGuild(role: Role, data: LockdownGuildData, reason: string) {
	const permissions = role.permissions.bitfield | BigInt(data.permissionsOriginal);
	if (permissions === role.permissions.bitfield) return false;

	await role.setPermissions(permissions, reason);
	return true;
}

/**
 * Gives a role the permissions it had before the channel was locked. Permissions changed since then are left as they are.
 * @param data The data of the lockdown, or `null` to only reset Send Messages if Skyra has none.
 * @returns Whether there was anything to give back.
 */
export async function unlockChannel(channel: LockdownChannel, role: Role, me: GuildMember, data: LockdownChannelData | null, reason: string) {
	const applied = data ? BigInt(data.permissionsApplied) : PermissionFlagsBits.SendMessages;
	const originalAllow = BigInt(data?.permissionsOriginalAllow ?? 0);
	const originalDeny = BigInt(data?.permissionsOriginalDeny ?? 0);

	const overwrite = channel.permissionOverwrites.cache.get(role.id);
	const changes = (overwrite?.deny.bitfield ?? 0n) & applied & ~originalDeny;
	if (overwrite && changes !== 0n) {
		const allow = changes & originalAllow;
		const isEmpty = (overwrite.allow.bitfield | allow) === 0n && (overwrite.deny.bitfield & ~changes) === 0n;
		if (isEmpty) await overwrite.delete(reason);
		else await channel.permissionOverwrites.edit(role, toOverwriteOptions(changes, allow, 0n), { reason });
	}

	if (data?.grantedAccess) {
		const other = findLockdown<LockdownChannelData>(
			(entry) => entry.type === LockdownType.Channel && entry.channelId === channel.id && entry.roleId !== role.id
		);
		// The last lockdown to end takes the access away:
		if (other) await other.update({ data: { ...other.data, grantedAccess: true } });
		else await revokeAccess(channel, me, reason);
	}

	return changes !== 0n;
}

export async function setThreadLocked(channel: LockdownThreadChannel, locked: boolean, reason: string) {
	const { archived } = channel;
	// Discord does not allow changes in archived threads, unless they are reopened at the same time:
	await channel.edit({ locked, archived: archived ? false : undefined, reason });
	if (archived) await channel.setArchived(true, reason).catch((error) => container.logger.error(error));
}

/**
 * Undoes a lockdown whose time ran out.
 * @param id The ID of the scheduled entry.
 */
export async function endLockdown(guild: Guild, id: number, data: LockdownData, reason: string) {
	const role = data.type === LockdownType.Thread ? null : guild.roles.cache.get(data.roleId);
	if (role === undefined) return;

	// Archived threads are not cached, so this may need a request:
	const channel = data.type === LockdownType.Guild ? null : await guild.channels.fetch(data.channelId);
	const target = data.type === LockdownType.Guild ? role : channel;
	if (isNullish(target)) return;

	await runLockdownOperation(guild, target, async () => {
		// A moderator may have unlocked it while this was waiting:
		if (!container.schedule.queue.some((entry) => entry.id === id)) return;

		if (data.type === LockdownType.Guild) {
			await unlockGuild(role!, data, reason);
		} else if (data.type === LockdownType.Channel) {
			await unlockChannel(channel as LockdownChannel, role!, await guild.members.fetchMe(), data, reason);
		} else if ((channel as LockdownThreadChannel).locked) {
			await setThreadLocked(channel as LockdownThreadChannel, false, reason);
		}
	});
}

function findLockdown<Data extends LockdownData>(predicate: (data: LockdownData) => boolean) {
	const entry = container.schedule.queue.find((entry) => entry.taskId === 'moderationEndLockdown' && predicate(entry.data as LockdownData));
	return (entry ?? null) as LockdownEntry<Data> | null;
}

/**
 * Whether Skyra could not manage the channel after locking it. Discord requires Connect to manage a voice channel, and
 * Skyra usually gets it from `@everyone`.
 */
function losesAccess(channel: LockdownChannel, role: Role, me: GuildMember, applied: bigint) {
	if ((applied & PermissionFlagsBits.Connect) === 0n || !me.roles.cache.has(role.id)) return false;

	const permissions = channel.permissionsFor(me);
	if (permissions.has(PermissionFlagsBits.Administrator) || !permissions.has(PermissionFlagsBits.Connect)) return false;
	return !channel.permissionOverwrites.cache.get(me.id)?.allow.has(PermissionFlagsBits.Connect);
}

async function revokeAccess(channel: LockdownChannel, me: GuildMember, reason: string) {
	const overwrite = channel.permissionOverwrites.cache.get(me.id);
	if (!overwrite) return;

	const isEmpty = overwrite.allow.bitfield === PermissionFlagsBits.Connect && overwrite.deny.bitfield === 0n;
	if (isEmpty) await overwrite.delete(reason);
	else await channel.permissionOverwrites.edit(me, { Connect: null }, { reason });
}

function toOverwriteOptions(bits: bigint, allow: bigint, deny: bigint) {
	return Object.fromEntries(
		PermissionsBits.toArray(bits).map((name) => {
			const bit = PermissionFlagsBits[name];
			return [name, (allow & bit) === bit ? true : (deny & bit) === bit ? false : null];
		})
	);
}
