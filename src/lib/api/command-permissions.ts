import { readSettings } from '#lib/database/settings/functions';
import type { PermissionsNode, ReadonlyGuildData } from '#lib/database/settings/types';
import { matchAny } from '#lib/database/utils/matchers/Command';
import { ModerationGroupCommand } from '#lib/moderation/structures/ModerationGroupCommand';
import type { SkyraCommand } from '#lib/structures';
import { PermissionLevels } from '#lib/types';
import { resolveOnErrorCodes } from '#utils/common';
import { getChatInputCommandName } from '#utils/slash-commands';
import { AsyncQueue } from '@sapphire/async-queue';
import { container } from '@sapphire/framework';
import { isNullish } from '@sapphire/utilities';
import {
	ApplicationCommandPermissionType,
	DiscordAPIError,
	PermissionFlagsBits,
	RESTJSONErrorCodes,
	type ApplicationCommandPermissions,
	type Guild,
	type GuildMember,
	type Snowflake
} from 'discord.js';
import { createHash } from 'node:crypto';

/** The most permissions Discord allows on a command, channels included. */
export const MaximumCommandPermissions = 100;

/**
 * The commands that took the place of others, as `/mute` only points to `/timeout`. Permission nodes for the old ones say
 * nothing about the new ones, so whether or not they apply to them is for the user to decide.
 */
const ReplacedCommands: ReadonlyMap<string, string> = new Map([
	['timeout', 'mute'],
	['untimeout', 'unmute']
]);

type RoleOrUser = ApplicationCommandPermissionType.Role | ApplicationCommandPermissionType.User;

export interface CommandPermissionChange {
	command: Snowflake;
	id: Snowflake;
	type: RoleOrUser;
	permission: boolean;
	/** The version of the command's permissions that the change was made for, from {@link getVersion}. */
	version: string;
}

export interface CommandPermissionProposal extends Omit<CommandPermissionChange, 'permission'> {
	/** What Discord has for this role or user, or `null` if it has nothing. */
	current: boolean | null;
	/** What Skyra's settings say, or `null` if they say different things about each subcommand. */
	permission: boolean | null;
	/** What Skyra's settings say about each subcommand, if they differ. */
	subcommands: { name: string; permission: boolean | null }[] | null;
	/** The command that the settings are for, if the proposal comes from what they say about the one it replaces. */
	replaces: string | null;
	/** What in Discord disagrees with the proposal: the command's own permissions, or the ones for all of Skyra. */
	conflict: 'command' | 'application' | null;
	/**
	 * The roles and users that Skyra or Discord deny the command or some of its subcommands, and that would be let in if this
	 * role was allowed, because Discord doesn't give their denial the same weight:
	 * - One allowed role is enough for members who also have a denied one.
	 * - A command's own permissions win over the ones for all of Skyra.
	 *
	 * A user's own permission wins over their roles', so giving them one solves it. The changes can be made without it, though.
	 */
	denied: Snowflake[];
	/** The roles that Discord allows and whose members would still be let in if this role was denied, unlike in Skyra. */
	allowed: Snowflake[];
	/**
	 * The roles and users that Skyra allows, and that would lose the command if this was denied without allowing it to them:
	 * everyone's permission applies to those who have no other, and a denied role's to members who also have an allowed one.
	 */
	dependents: Snowflake[];
}

export interface CommandPermissionsPreview {
	/** The registered commands, with how many permissions each has in Discord, and the command each took the place of. */
	commands: { id: Snowflake; name: string; size: number; replaces: string | null }[];
	users: { id: Snowflake; name: string }[];
	/** The names of the users who have permission nodes but aren't in the server, so they have no proposals. */
	absentUsers: string[];
	proposals: CommandPermissionProposal[];
	/** The amount of permissions that Discord already has as Skyra's settings say. */
	unchanged: number;
	/** The names of the commands that are disabled in the server's settings. */
	disabled: string[];
	/** Whether or not there are administrator roles, as Skyra uses Manage Server when there are none. */
	hasAdministratorRoles: boolean;
	/** Whether or not there are moderator roles, as Skyra uses Ban Members when there are none. */
	hasModeratorRoles: boolean;
	/** The permissions the member needs for Discord to accept the changes. */
	missingPermissions: string[];
}

export interface CommandPermissionsResult {
	command: Snowflake;
	status: 'applied' | 'outdated' | 'full' | 'rejected' | 'failed';
}

interface RegisteredCommand {
	id: Snowflake;
	name: string;
	command: SkyraCommand;
	/** The commands it runs, one for each subcommand in {@link ModerationGroupCommand}s. */
	parts: { name: string; command: SkyraCommand }[];
}

interface Target {
	id: Snowflake;
	type: RoleOrUser;
	/** The roles a user has. */
	roles: readonly Snowflake[];
}

const enum Source {
	Node,
	Moderator,
	Administrator
}

interface Verdict {
	permission: boolean;
	source: Source;
}

export function getRegisteredCommands(guildId: Snowflake): RegisteredCommand[] {
	const entries: RegisteredCommand[] = [];
	for (const command of container.stores.get('commands').values() as Iterable<SkyraCommand>) {
		const registry = command.applicationCommandRegistry;
		const parts =
			command instanceof ModerationGroupCommand
				? [...command.getSubcommands()].map(([name, command]) => ({ name, command: command as SkyraCommand }))
				: [{ name: command.name, command }];

		const name = getChatInputCommandName(command);
		for (const id of [...registry.globalChatInputCommandIds, ...(registry.guildIdToChatInputCommandIds.get(guildId) ?? [])]) {
			entries.push({ id, name: `/${name}`, command, parts });
		}

		const contextMenuName = [...registry.contextMenuCommands].find((nameOrId) => !/^\d+$/.test(nameOrId));
		for (const id of [...registry.globalContextMenuCommandIds, ...(registry.guildIdToContextMenuCommandIds.get(guildId) ?? [])]) {
			entries.push({ id, name: contextMenuName!, command, parts });
		}
	}

	return entries.sort((a, b) => a.name.localeCompare(b.name));
}

/**
 * Works out what Discord's command permissions need for Skyra's roles and permission nodes to keep working the same way
 * in slash commands. It changes nothing.
 */
export async function previewCommandPermissions(guild: Guild, settings: ReadonlyGuildData, viewer: GuildMember): Promise<CommandPermissionsPreview> {
	const commands = getRegisteredCommands(guild.id);
	const existing = await guild.commands.permissions.fetch({});
	const allApplication = existing.get(guild.client.application.id) ?? [];
	const application = withoutChannels(allApplication);

	// The users who can't use any of Skyra's commands matter too, as allowing one to a role of theirs would let them in:
	const deniedUsers = application.filter((entry) => entry.type === ApplicationCommandPermissionType.User && !entry.permission);
	const userIds = [...new Set([...settings.permissionsUsers, ...deniedUsers].map((entry) => entry.id))];
	const fetched = await Promise.all(userIds.map((id) => resolveOnErrorCodes(guild.members.fetch(id), RESTJSONErrorCodes.UnknownMember)));
	const members = fetched.filter((member) => !isNullish(member));
	const absentUsers = await Promise.all(
		settings.permissionsUsers.filter((node) => !members.some((member) => member.id === node.id)).map((node) => fetchUserName(guild, node.id))
	);

	const skyra = new SkyraPermissions(guild, settings);
	const targets: Target[] = [
		...skyra.roles.map((id) => ({ id, type: ApplicationCommandPermissionType.Role as const, roles: [] })),
		...members.map((member) => ({
			id: member.id,
			type: ApplicationCommandPermissionType.User as const,
			roles: [...member.roles.cache.keys()]
		}))
	];

	const proposals: CommandPermissionProposal[] = [];
	let unchanged = 0;
	for (const command of commands) {
		const allPermissions = existing.get(command.id) ?? [];
		const permissions = withoutChannels(allPermissions);
		const version = getVersion(allPermissions, allApplication, settings, skyra);
		const replaced = container.stores.get('commands').get(ReplacedCommands.get(command.command.name) ?? '') as SkyraCommand | undefined;
		const verdicts = new Map<Snowflake, (Verdict | null)[]>();
		const replacements = new Set<Snowflake>();
		for (const target of targets) {
			const member = members.find((member) => member.id === target.id);
			const run = (command: SkyraCommand) => (member ? skyra.runUser(member, command) : skyra.runRole(target.id, command));
			const parts = command.parts.map((part) => run(part.command));
			// If a node for this one already applies to them, from everyone or from one of their roles, there's nothing to suggest:
			const isCovered = [guild.id, ...target.roles].some((id) => skyra.runRole(id, command.command)?.source === Source.Node);
			const replacement = replaced && !isCovered ? getReplacement(parts[0], run(replaced)) : null;
			if (replacement) replacements.add(target.id);
			verdicts.set(target.id, replacement ? [replacement] : parts);
		}

		// What Discord has for a reason other than Skyra's settings, so an earlier run doesn't conflict with this one:
		const foreign = permissions.filter((entry) => getPermission(verdicts.get(entry.id)) !== entry.permission);

		for (const target of targets) {
			const parts = verdicts.get(target.id)!;
			if (parts.every((part) => part === null)) continue;

			const permission = getPermission(parts);
			const current = permissions.find((entry) => entry.id === target.id)?.permission ?? null;
			// If the subcommands differ, whatever Discord has was already chosen by somebody:
			if (current !== null && (permission === null || permission === current)) {
				++unchanged;
				continue;
			}

			proposals.push({
				command: command.id,
				id: target.id,
				type: target.type,
				version,
				current,
				permission,
				subcommands:
					permission === null
						? command.parts.map((part, index) => ({ name: part.name, permission: parts[index]?.permission ?? null }))
						: null,
				replaces: replacements.has(target.id) ? replaced!.name : null,
				conflict: permission === null ? null : getConflict(guild.id, target, permission, foreign, application),
				...getOverlaps(guild.id, skyra, target, targets, permissions, application, verdicts, replacements)
			});
		}
	}

	return {
		commands: commands.map(({ id, name, command }) => ({
			id,
			name,
			size: existing.get(id)?.length ?? 0,
			replaces: ReplacedCommands.get(command.name) ?? null
		})),
		users: members.map((member) => ({ id: member.id, name: member.displayName })),
		absentUsers,
		proposals,
		unchanged,
		disabled: commands
			// The command that holds the subcommands can be disabled too, apart from them:
			.filter(({ command, parts }) =>
				[command, ...parts.map((part) => part.command)].some((entry) => matchAny(settings.disabledCommands, entry))
			)
			.map((command) => command.name),
		hasAdministratorRoles: settings.rolesAdmin.length > 0,
		hasModeratorRoles: settings.rolesModerator.length > 0,
		missingPermissions: viewer.permissions.missing(PermissionFlagsBits.ManageGuild | PermissionFlagsBits.ManageRoles)
	};
}

/**
 * Adds the changes to the permissions each command has in Discord, leaving the rest as they are.
 *
 * @param guild The guild to change the permissions of.
 * @param token The access token of the user making the changes, as Discord doesn't let bots make them.
 * @param changes The changes to make.
 */
export async function applyCommandPermissions(guild: Guild, token: string, changes: readonly CommandPermissionChange[]) {
	const results: CommandPermissionsResult[] = [];
	let failed = false;
	for (const [command, entries] of Map.groupBy(changes, (change) => change.command)) {
		// If Discord can't be reached, the rest would only fail too, and the user needs to know what was already changed:
		if (failed) {
			results.push({ command, status: 'failed' });
			continue;
		}

		try {
			results.push({ command, status: await runInQueue(`${guild.id}.${command}`, () => applyToCommand(guild, token, command, entries)) });
		} catch (error) {
			container.logger.error(`[COMMAND-PERMISSIONS] Failed to change ${command} in ${guild.id}:`, error);
			results.push({ command, status: 'failed' });
			failed = true;
		}
	}

	return results;
}

const queues = new Map<string, AsyncQueue>();

/**
 * Changes a command's permissions one request at a time, so none of them replaces the list another just wrote.
 */
async function runInQueue<T>(key: string, cb: () => Promise<T>): Promise<T> {
	let queue = queues.get(key);
	if (!queue) queues.set(key, (queue = new AsyncQueue()));

	await queue.wait();
	try {
		return await cb();
	} finally {
		queue.shift();
		if (queue.remaining === 0) queues.delete(key);
	}
}

async function applyToCommand(
	guild: Guild,
	token: string,
	command: Snowflake,
	changes: readonly CommandPermissionChange[]
): Promise<CommandPermissionsResult['status']> {
	// Discord only takes the whole list, so it has to be read right before each write to not undo somebody else's changes:
	const existing = await guild.commands.permissions.fetch({});
	const current = existing.get(command) ?? [];

	// Somebody changed the permissions or Skyra's settings after the preview, so what the user agreed to may no longer be right:
	const settings = await readSettings(guild);
	const version = getVersion(current, existing.get(guild.client.application.id) ?? [], settings, new SkyraPermissions(guild, settings));
	if (changes.some((change) => change.version !== version)) return 'outdated';

	// A channel can have the same ID as everyone's role, see `withoutChannels`:
	const getKey = ({ id, type }: Pick<ApplicationCommandPermissions, 'id' | 'type'>) => `${type}:${id}`;
	const permissions = new Map(current.map((entry) => [getKey(entry), entry]));
	for (const { id, type, permission } of changes) permissions.set(getKey({ id, type }), { id, type, permission });
	if (permissions.size > MaximumCommandPermissions) return 'full';

	try {
		await guild.commands.permissions.set({ command, token, permissions: [...permissions.values()] });
		return 'applied';
	} catch (error) {
		if (!(error instanceof DiscordAPIError)) throw error;
		container.logger.warn(`[COMMAND-PERMISSIONS] Discord rejected ${command} in ${guild.id}: ${error.code} ${error.message}`);
		return 'rejected';
	}
}

/**
 * Leaves out the permissions for channels, which aren't about who can use a command. In servers from before August 2017,
 * the first channel has the same ID as the server, and so as everyone's role.
 */
function withoutChannels(permissions: readonly ApplicationCommandPermissions[]) {
	return permissions.filter((entry) => entry.type !== ApplicationCommandPermissionType.Channel);
}

/**
 * Identifies everything that decides who can use a command: its own permissions in Discord, the ones for all of Skyra, and
 * the settings the proposals are made from.
 */
function getVersion(
	command: readonly ApplicationCommandPermissions[],
	application: readonly ApplicationCommandPermissions[],
	settings: ReadonlyGuildData,
	skyra: SkyraPermissions
) {
	const { rolesAdmin, rolesModerator, permissionsRoles, permissionsUsers } = settings;
	const serialize = (permissions: readonly ApplicationCommandPermissions[]) =>
		permissions.map(({ id, type, permission }) => `${type}:${id}:${permission}`).sort();
	return createHash('sha256')
		.update(
			JSON.stringify([serialize(command), serialize(application), rolesAdmin, rolesModerator, permissionsRoles, permissionsUsers, skyra.roles])
		)
		.digest('base64url');
}

async function fetchUserName(guild: Guild, id: Snowflake) {
	try {
		return (await guild.client.users.fetch(id)).username;
	} catch {
		return id;
	}
}

/**
 * Answers what Skyra's settings say about a role or user, in the same order as the preconditions for message commands:
 * administrators first, then nodes, and then the command's level.
 */
class SkyraPermissions {
	/** The roles that have a say in who can use commands, highest first. */
	public readonly roles: readonly Snowflake[];
	readonly #guildId: Snowflake;
	readonly #settings: ReadonlyGuildData;
	readonly #nodes: ReadonlyMap<Snowflake, PermissionsNode>;

	public constructor(guild: Guild, settings: ReadonlyGuildData) {
		this.#guildId = guild.id;
		this.#settings = settings;
		this.#nodes = new Map([...settings.permissionsRoles, ...settings.permissionsUsers].map((node) => [node.id, node]));

		const ids = new Set([...settings.rolesAdmin, ...settings.rolesModerator, ...settings.permissionsRoles.map((node) => node.id)]);
		this.roles = [...ids]
			.map((id) => guild.roles.cache.get(id))
			.filter((role) => !isNullish(role))
			.sort((a, b) => b.comparePositionTo(a))
			.map((role) => role.id);
	}

	public runRole(id: Snowflake, command: SkyraCommand): Verdict | null {
		const node = this.#runNode(id, command);
		// Skyra has never let nodes allow a command to everyone, and it isn't something to turn on by accident:
		if (id === this.#guildId) return node === false ? { permission: false, source: Source.Node } : null;

		const { rolesAdmin, rolesModerator } = this.#settings;
		const { permissionLevel } = command;
		if (rolesAdmin.includes(id)) {
			// Nodes do not apply to administrators, so they need to be let in if another role of theirs is denied:
			const needed =
				permissionLevel === PermissionLevels.Everyone
					? this.#settings.permissionsRoles.some((node) => this.#runNode(node.id, command) === false)
					: permissionLevel === PermissionLevels.Moderator || permissionLevel === PermissionLevels.Administrator;
			return needed ? { permission: true, source: Source.Administrator } : null;
		}

		if (node !== null) return { permission: node, source: Source.Node };
		if (rolesModerator.includes(id) && permissionLevel === PermissionLevels.Moderator && this.#runNode(this.#guildId, command) !== false) {
			return { permission: true, source: Source.Moderator };
		}

		return null;
	}

	public runUser(member: GuildMember, command: SkyraCommand): Verdict | null {
		if (member.id === member.guild.ownerId || this.#isAdministrator(member)) return null;

		const node = this.#runNode(member.id, command);
		return node === null ? null : { permission: node, source: Source.Node };
	}

	/**
	 * Whether or not Skyra lets a member with both roles use the command, which is what Discord always does.
	 */
	public isAllowedOver(allowed: Snowflake, verdict: Verdict | null, denied: Snowflake) {
		if (!verdict?.permission) return false;
		if (verdict.source === Source.Administrator) return true;
		return verdict.source === Source.Node && this.roles.indexOf(allowed) < this.roles.indexOf(denied);
	}

	#runNode(id: Snowflake, command: SkyraCommand): boolean | null {
		const node = this.#nodes.get(id);
		if (node === undefined || command.guarded || command.permissionLevel === PermissionLevels.BotOwner) return null;
		if (matchAny(node.allow, command)) return true;
		if (matchAny(node.deny, command)) return false;
		return null;
	}

	#isAdministrator(member: GuildMember) {
		const roles = this.#settings.rolesAdmin;
		return roles.length === 0 ? member.permissions.has(PermissionFlagsBits.ManageGuild) : roles.some((id) => member.roles.cache.has(id));
	}
}

/**
 * Gets what the settings say about the command that another replaced, or `null` if they already cover the new one: they have
 * a node for it, or they say the same about both.
 */
function getReplacement(verdict: Verdict | null, replaced: Verdict | null): Verdict | null {
	if (verdict === null) return replaced;
	// Moderators can use both, unless a node denies them the old one. It can be everyone's, which leaves them without a verdict:
	if (verdict.source !== Source.Moderator || replaced?.permission) return null;
	return { permission: false, source: Source.Node };
}

/**
 * Gets the one permission Discord can hold for a command, or `null` if there is none or its subcommands differ.
 */
function getPermission(parts: readonly (Verdict | null)[] | undefined): boolean | null {
	const permission = parts?.[0]?.permission ?? null;
	return parts?.every((part) => (part?.permission ?? null) === permission) ? permission : null;
}

/**
 * Resolves what a set of permissions says about a role or user: their own, their roles', and then everyone's.
 * @see {@link https://docs.discord.com/developers/change-log}, "Upcoming Application Command Permission Changes" (November 2022), which has a flowchart.
 */
function resolvePermission(guildId: Snowflake, target: Target, permissions: readonly ApplicationCommandPermissions[]): boolean | null {
	const own = permissions.find((entry) => entry.id === target.id);
	if (own) return own.permission;

	const roles = permissions.filter((entry) => entry.id !== guildId && target.roles.includes(entry.id));
	if (roles.length > 0) return roles.some((entry) => entry.permission);

	return permissions.find((entry) => entry.id === guildId)?.permission ?? null;
}

function getConflict(
	guildId: Snowflake,
	target: Target,
	permission: boolean,
	command: readonly ApplicationCommandPermissions[],
	application: readonly ApplicationCommandPermissions[]
): CommandPermissionProposal['conflict'] {
	const commandPermission = resolvePermission(guildId, target, command);
	if (commandPermission !== null) return commandPermission === permission ? null : 'command';

	// A command's own permissions win over the application's, so allowing it would open what was closed. An application
	// can't allow what a command asks a permission for, so denying it closes nothing that was opened on purpose:
	return permission && resolvePermission(guildId, target, application) === false ? 'application' : null;
}

function getOverlaps(
	guildId: Snowflake,
	skyra: SkyraPermissions,
	target: Target,
	targets: readonly Target[],
	permissions: readonly ApplicationCommandPermissions[],
	application: readonly ApplicationCommandPermissions[],
	verdicts: ReadonlyMap<Snowflake, readonly (Verdict | null)[]>,
	replacements: ReadonlySet<Snowflake>
): Pick<CommandPermissionProposal, 'denied' | 'allowed' | 'dependents'> {
	// A user's own permission always decides, whatever their roles have:
	if (target.type === ApplicationCommandPermissionType.User) return { denied: [], allowed: [], dependents: [] };

	// What comes from the replaced command says nothing against a node for this one, whichever role is higher:
	const isAllowedOver = (allowed: Snowflake, denied: Snowflake, every = true) => {
		if (replacements.has(allowed) && !replacements.has(denied)) return false;
		const check = (verdict: Verdict | null) => skyra.isAllowedOver(allowed, verdict, denied);
		const parts = verdicts.get(allowed) ?? [];
		return every ? parts.length > 0 && parts.every(check) : parts.some(check);
	};

	const dependents = targets
		.filter(({ id, type, roles }) => {
			if (id === target.id || permissions.some((entry) => entry.id === id)) return false;

			const isAllowed = verdicts.get(id)!.some((verdict) => verdict?.permission);
			if (type === ApplicationCommandPermissionType.User && target.id !== guildId) return roles.includes(target.id) && isAllowed;
			// Everyone's permission goes after the rest, and being denied the replaced command never took this one from anyone:
			if (target.id === guildId || (replacements.has(target.id) && !replacements.has(id))) return isAllowed;
			return isAllowedOver(id, target.id, false);
		})
		.map(({ id }) => id);
	if (target.id === guildId) return { denied: [], allowed: [], dependents };

	const current = new Map(
		permissions.filter((entry) => entry.type === ApplicationCommandPermissionType.Role).map((entry) => [entry.id, entry.permission])
	);
	const isDeniedInSkyra = (id: Snowflake) => verdicts.get(id)?.some((verdict) => verdict?.permission === false) ?? false;

	// Being denied all of Skyra keeps nobody out of a command that is allowed to everyone, nor the members of a role that is
	// allowed all of Skyra, as one allowed role is enough there too:
	const isOpen = permissions.some((entry) => entry.id === guildId && entry.permission);
	const isTargetAllowed = application.some((entry) => entry.id === target.id && entry.permission);
	const isDeniedInApplication = (id: Snowflake) => !isOpen && application.some((entry) => entry.id === id && !entry.permission);

	const applicationRoles = application.filter((entry) => entry.type === ApplicationCommandPermissionType.Role).map((entry) => entry.id);
	const others = [...new Set([...skyra.roles, ...current.keys(), ...applicationRoles])].filter((id) => id !== target.id && id !== guildId);
	const roles = others.filter((id) => {
		if (isDeniedInApplication(id) && !isTargetAllowed && current.get(id) !== true) return true;
		return isDeniedInSkyra(id) ? !isAllowedOver(target.id, id) : current.get(id) === false;
	});

	const users = targets.filter(
		(user) =>
			user.type === ApplicationCommandPermissionType.User &&
			user.roles.includes(target.id) &&
			(isDeniedInSkyra(user.id) || isDeniedInApplication(user.id)) &&
			// Their own permission wins over their roles', and if another role already lets them in, this one changes nothing:
			!permissions.some((entry) => entry.id === user.id) &&
			resolvePermission(guildId, user, permissions) !== true
	);

	return {
		denied: [...roles, ...users.map((user) => user.id)],
		allowed: others.filter((id) => current.get(id) === true && !isAllowedOver(id, target.id)),
		dependents
	};
}
