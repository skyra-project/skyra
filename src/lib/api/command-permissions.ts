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
import { setImmediate } from 'node:timers/promises';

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
	/** The registered commands, with the command each took the place of. */
	commands: { id: Snowflake; name: string; replaces: string | null }[];
	users: { id: Snowflake; name: string }[];
	/** The names of the users who have permission nodes but aren't in the server, so they have no proposals. */
	absentUsers: string[];
	proposals: CommandPermissionProposal[];
	/** The amount of permissions that Discord already has as Skyra's settings say. */
	unchanged: number;
	/** The names of the commands that were left out, as they'd have more permissions than Discord allows. */
	oversized: string[];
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
	// The settings can be edited during the requests below, in which case applying the changes has to be refused:
	const skyra = new SkyraPermissions(guild, settings);
	const settingsVersion = getSettingsVersion(settings, skyra);

	const commands = getRegisteredCommands(guild.id);
	const existing = await guild.commands.permissions.fetch({});
	const allApplication = existing.get(guild.client.application.id) ?? [];
	const application = withoutChannels(allApplication);

	const members = await fetchMembers(guild, settings, application);
	const absentUsers = await Promise.all(
		settings.permissionsUsers.filter((node) => !members.some((member) => member.id === node.id)).map((node) => fetchUserName(guild, node.id))
	);

	const membersVersion = getMembersVersion(members, existing, skyra);
	const membersById = new Map(members.map((member) => [member.id, member]));
	const targets: Target[] = [
		...skyra.roles.map((id) => ({ id, type: ApplicationCommandPermissionType.Role as const, roles: [] })),
		...members.map((member) => ({
			id: member.id,
			type: ApplicationCommandPermissionType.User as const,
			roles: [...member.roles.cache.keys()]
		}))
	];

	const proposals: CommandPermissionProposal[] = [];
	const oversized: string[] = [];
	let unchanged = 0;
	for (const command of commands) {
		// Some servers have a lot of roles, so the bot gets to do something else between commands:
		await setImmediate();

		const allPermissions = existing.get(command.id) ?? [];
		const permissions = withoutChannels(allPermissions);
		const version = getVersion(allPermissions, allApplication, settingsVersion, membersVersion);
		const replaced = container.stores.get('commands').get(ReplacedCommands.get(command.command.name) ?? '') as SkyraCommand | undefined;
		const verdicts = new Map<Snowflake, (Verdict | null)[]>();
		const replacements = new Set<Snowflake>();
		for (const target of targets) {
			const member = membersById.get(target.id);
			const run = (command: SkyraCommand) => (member ? skyra.runUser(member, command) : skyra.runRole(target.id, command));
			const parts = command.parts.map((part) => run(part.command));
			// If a node for this one already applies to them, from everyone or from one of their roles, there's nothing to suggest:
			const isCovered = () => [guild.id, ...target.roles].some((id) => skyra.runRole(id, command.command)?.source === Source.Node);
			const replacement = replaced && !isCovered() ? getReplacement(parts[0], run(replaced)) : null;
			if (replacement) replacements.add(target.id);
			verdicts.set(target.id, replacement ? [replacement] : parts);
		}

		const current = new Map(permissions.map((entry) => [entry.id, entry.permission]));
		const added = targets.filter(({ id }) => !current.has(id) && verdicts.get(id)!.some((verdict) => verdict !== null));
		if (allPermissions.length + added.length > MaximumCommandPermissions) {
			oversized.push(command.name);
			continue;
		}

		// What Discord has for a reason other than Skyra's settings, so an earlier run doesn't conflict with this one:
		const foreign = permissions.filter((entry) => getPermission(verdicts.get(entry.id)) !== entry.permission);

		const getOverlaps = createOverlapResolver(guild.id, skyra, targets, permissions, application, verdicts, replacements);
		for (const target of targets) {
			const parts = verdicts.get(target.id)!;
			if (parts.every((part) => part === null)) continue;

			const permission = getPermission(parts);
			const existingPermission = current.get(target.id) ?? null;
			// If the subcommands differ, whatever Discord has was already chosen by somebody:
			if (existingPermission !== null && (permission === null || permission === existingPermission)) {
				++unchanged;
				continue;
			}

			proposals.push({
				command: command.id,
				id: target.id,
				type: target.type,
				version,
				current: existingPermission,
				permission,
				subcommands:
					permission === null
						? command.parts.map((part, index) => ({ name: part.name, permission: parts[index]?.permission ?? null }))
						: null,
				replaces: replacements.has(target.id) ? replaced!.name : null,
				conflict: permission === null ? null : getConflict(guild.id, target, permission, foreign, application),
				...getOverlaps(target)
			});
		}
	}

	return {
		commands: commands.map(({ id, name, command }) => ({ id, name, replaces: ReplacedCommands.get(command.name) ?? null })),
		users: members.map((member) => ({ id: member.id, name: member.displayName })),
		absentUsers,
		proposals,
		unchanged,
		oversized,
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
	const absent = new Set<Snowflake>();
	let failed = false;
	for (const [command, entries] of Map.groupBy(changes, (change) => change.command)) {
		// If Discord can't be reached, the rest would only fail too, and the user needs to know what was already changed:
		if (failed) {
			results.push({ command, status: 'failed' });
			continue;
		}

		try {
			results.push({
				command,
				status: await runInQueue(`${guild.id}.${command}`, () => applyToCommand(guild, token, command, entries, absent))
			});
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
	changes: readonly CommandPermissionChange[],
	absent: Set<Snowflake>
): Promise<CommandPermissionsResult['status']> {
	// Getting the members can take a while, so it goes before reading what is about to be changed:
	const previous = await guild.commands.permissions.fetch({});
	const denied = withoutChannels(previous.get(guild.client.application.id) ?? []);
	const members = await fetchMembers(guild, await readSettings(guild), denied, absent);

	// Discord only takes the whole list, so it has to be read right before each write to not undo somebody else's changes:
	const existing = await guild.commands.permissions.fetch({});
	const settings = await readSettings(guild);
	const current = existing.get(command) ?? [];

	// Somebody changed the permissions, Skyra's settings, or the roles of the members they're about after the preview, so what
	// the user agreed to may no longer be right:
	const application = existing.get(guild.client.application.id) ?? [];
	const skyra = new SkyraPermissions(guild, settings);
	const version = getVersion(current, application, getSettingsVersion(settings, skyra), getMembersVersion(members, existing, skyra));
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
 * Gets the members that have permission nodes of their own, and the ones who can't use any of Skyra's commands, as allowing
 * one to a role of theirs would let them in.
 * @param absent The users who are known to not be in the server, to not ask Discord for them again.
 */
async function fetchMembers(
	guild: Guild,
	settings: ReadonlyGuildData,
	application: readonly ApplicationCommandPermissions[],
	absent = new Set<Snowflake>()
): Promise<GuildMember[]> {
	const denied = application.filter((entry) => entry.type === ApplicationCommandPermissionType.User && !entry.permission);
	const ids = new Set([...settings.permissionsUsers, ...denied].map((entry) => entry.id));
	const members = await Promise.all(
		[...ids].map(async (id) => {
			if (absent.has(id)) return guild.members.cache.get(id);

			const member = await resolveOnErrorCodes(guild.members.fetch(id), RESTJSONErrorCodes.UnknownMember);
			if (isNullish(member)) absent.add(id);
			return member;
		})
	);
	return members.filter((member) => !isNullish(member));
}

/**
 * Leaves out the permissions for channels, which aren't about who can use a command. In servers from before August 2017,
 * the first channel has the same ID as the server, and so as everyone's role.
 */
function withoutChannels(permissions: readonly ApplicationCommandPermissions[]) {
	return permissions.filter((entry) => entry.type !== ApplicationCommandPermissionType.Channel);
}

/**
 * Identifies everything that decides who can use a command: its own permissions in Discord, the ones for all of Skyra, the
 * settings the proposals are made from, from {@link getSettingsVersion}, and the members they are about, from
 * {@link getMembersVersion}.
 */
function getVersion(
	command: readonly ApplicationCommandPermissions[],
	application: readonly ApplicationCommandPermissions[],
	settings: string,
	members: string
) {
	const serialize = (permissions: readonly ApplicationCommandPermissions[]) =>
		permissions.map(({ id, type, permission }) => `${type}:${id}:${permission}`).sort();
	return hash([serialize(command), serialize(application), settings, members]);
}

function getSettingsVersion(
	{ disabledCommands, rolesAdmin, rolesModerator, permissionsRoles, permissionsUsers }: ReadonlyGuildData,
	skyra: SkyraPermissions
) {
	return hash([disabledCommands, rolesAdmin, rolesModerator, permissionsRoles, permissionsUsers, skyra.roles]);
}

function getMembersVersion(
	members: readonly GuildMember[],
	existing: ReadonlyMap<Snowflake, readonly ApplicationCommandPermissions[]>,
	skyra: SkyraPermissions
) {
	// Members get and lose roles all the time, so only the ones that have a say in this count:
	const roles = new Set([...skyra.roles, ...[...existing.values()].flat().map((entry) => entry.id)]);
	const getRoles = (member: GuildMember) => [...member.roles.cache.keys()].filter((id) => roles.has(id)).sort();
	return hash(members.map((member) => [member.id, skyra.isExempt(member), getRoles(member)]).sort(([a], [b]) => (a < b ? -1 : 1)));
}

function hash(value: unknown) {
	return createHash('sha256').update(JSON.stringify(value)).digest('base64url');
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
	readonly #positions: ReadonlyMap<Snowflake, number>;
	readonly #deniedToRoles = new Map<SkyraCommand, boolean>();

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
		this.#positions = new Map(this.roles.map((id, index) => [id, index]));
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
					? this.#isDeniedToAnyRole(command)
					: permissionLevel === PermissionLevels.Moderator || permissionLevel === PermissionLevels.Administrator;
			return needed ? { permission: true, source: Source.Administrator } : null;
		}

		if (node !== null) return { permission: node, source: Source.Node };
		if (rolesModerator.includes(id) && permissionLevel === PermissionLevels.Moderator && this.#runNode(this.#guildId, command) !== false) {
			return { permission: true, source: Source.Moderator };
		}

		return null;
	}

	/** Whether nodes don't apply to a member. */
	public isExempt(member: GuildMember) {
		return member.id === member.guild.ownerId || this.#isAdministrator(member);
	}

	public runUser(member: GuildMember, command: SkyraCommand): Verdict | null {
		if (this.isExempt(member)) return null;

		const node = this.#runNode(member.id, command);
		return node === null ? null : { permission: node, source: Source.Node };
	}

	/**
	 * Whether or not Skyra lets a member with both roles use the command, which is what Discord always does.
	 */
	public isAllowedOver(allowed: Snowflake, verdict: Verdict | null, denied: Snowflake) {
		if (!verdict?.permission) return false;
		if (verdict.source === Source.Administrator) return true;
		return verdict.source === Source.Node && this.#getPosition(allowed) < this.#getPosition(denied);
	}

	#getPosition(id: Snowflake) {
		return this.#positions.get(id) ?? -1;
	}

	#isDeniedToAnyRole(command: SkyraCommand) {
		let denied = this.#deniedToRoles.get(command);
		if (denied === undefined) {
			denied = this.#settings.permissionsRoles.some((node) => this.#runNode(node.id, command) === false);
			this.#deniedToRoles.set(command, denied);
		}

		return denied;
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

/**
 * Prepares what is the same for all of a command's roles, and gets a function to find the ones each of them overlaps with.
 */
function createOverlapResolver(
	guildId: Snowflake,
	skyra: SkyraPermissions,
	targets: readonly Target[],
	permissions: readonly ApplicationCommandPermissions[],
	application: readonly ApplicationCommandPermissions[],
	verdicts: ReadonlyMap<Snowflake, readonly (Verdict | null)[]>,
	replacements: ReadonlySet<Snowflake>
): (target: Target) => Pick<CommandPermissionProposal, 'denied' | 'allowed' | 'dependents'> {
	const current = new Map(permissions.map((entry) => [entry.id, entry.permission]));
	const hasVerdict = (id: Snowflake, permission: boolean) => verdicts.get(id)?.some((verdict) => verdict?.permission === permission) ?? false;

	// What comes from the replaced command says nothing against a node for this one, whichever role is higher:
	const isAllowedOver = (allowed: Snowflake, denied: Snowflake, every = true) => {
		if (replacements.has(allowed) && !replacements.has(denied)) return false;
		const check = (verdict: Verdict | null) => skyra.isAllowedOver(allowed, verdict, denied);
		const parts = verdicts.get(allowed) ?? [];
		return every ? parts.length > 0 && parts.every(check) : parts.some(check);
	};

	// Being denied all of Skyra keeps nobody out of a command that is allowed to everyone, nor the members of a role that is
	// allowed all of Skyra, as one allowed role is enough there too:
	const isOpen = current.get(guildId) === true;
	const applicationAllowed = new Set(application.filter((entry) => entry.permission).map((entry) => entry.id));
	const applicationDenied = new Set(isOpen ? [] : application.filter((entry) => !entry.permission).map((entry) => entry.id));

	const getRoles = (entries: readonly ApplicationCommandPermissions[]) =>
		entries.filter((entry) => entry.type === ApplicationCommandPermissionType.Role).map((entry) => entry.id);
	const roles = [...new Set([...skyra.roles, ...getRoles(permissions), ...getRoles(application)])].filter((id) => id !== guildId);
	const allowedRoles = roles.filter((id) => current.get(id) === true);
	const applicationDeniedRoles = new Set(roles.filter((id) => applicationDenied.has(id) && current.get(id) !== true));
	const deniedRoles = roles.filter((id) => applicationDeniedRoles.has(id) || hasVerdict(id, false) || current.get(id) === false);

	const deniedUsers = targets.filter(
		(user) =>
			user.type === ApplicationCommandPermissionType.User &&
			(hasVerdict(user.id, false) || applicationDenied.has(user.id)) &&
			// Their own permission wins over their roles', and if another role already lets them in, this one changes nothing:
			!current.has(user.id) &&
			resolvePermission(guildId, user, permissions) !== true
	);

	const allowedTargets = targets.filter(({ id }) => !current.has(id) && hasVerdict(id, true));

	return (target) => {
		// A user's own permission always decides, whatever their roles have:
		if (target.type === ApplicationCommandPermissionType.User) return { denied: [], allowed: [], dependents: [] };

		// Everyone's permission goes after the rest, so anyone who is allowed anything depends on it:
		if (target.id === guildId) return { denied: [], allowed: [], dependents: allowedTargets.map(({ id }) => id) };

		const dependents = allowedTargets.filter(({ id, type, roles }) => {
			if (id === target.id || id === guildId) return false;
			if (type === ApplicationCommandPermissionType.User) return roles.includes(target.id);
			// Being denied the replaced command never took this one from anyone:
			if (replacements.has(target.id) && !replacements.has(id)) return true;
			return isAllowedOver(id, target.id, false);
		});

		const isTargetAllowed = applicationAllowed.has(target.id);
		const denied = deniedRoles.filter((id) => {
			if (id === target.id) return false;
			if (applicationDeniedRoles.has(id) && !isTargetAllowed) return true;
			return hasVerdict(id, false) ? !isAllowedOver(target.id, id) : current.get(id) === false;
		});

		return {
			denied: [...denied, ...deniedUsers.filter((user) => user.roles.includes(target.id)).map((user) => user.id)],
			allowed: allowedRoles.filter((id) => id !== target.id && !isAllowedOver(id, target.id)),
			dependents: dependents.map(({ id }) => id)
		};
	};
}
