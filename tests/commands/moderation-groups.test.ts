import { deleteSettingsCached, readSettings } from '#lib/database';
import { getDefaultGuildSettings } from '#lib/database/settings/constants';
import { getAction } from '#lib/moderation';
import { TypeVariation } from '#utils/moderationConstants';
import { UserError, container } from '@sapphire/framework';
import { GuildMemberRoleManager, PermissionFlagsBits } from 'discord.js';
import { resolve } from 'node:path';
import type { MockInstance } from 'vitest';
import { UserPrecondition } from '../../src/preconditions/Enabled.js';
import { UserListener as DeniedListener } from '../../src/listeners/commands/chatInputCommandDenied.js';
import { UserListener as RegisteredListener } from '../../src/listeners/commands/applicationCommandRegistriesRegistered.js';
import { client, commands, createGuild, createGuildMember, createRole, createUser } from '../mocks/MockInstances.js';

const guild = createGuild({ id: '541738403230777351', owner_id: '2' });
const permissions = (value: bigint) => value.toString();
createRole({ id: guild.id, permissions: '0' }, guild);
const previous = createRole({ id: '541738403230777352', position: 1, permissions: '0' }, guild);
const next = createRole({ id: '541738403230777353', position: 2, permissions: '0' }, guild);
const other = createRole({ id: '541738403230777354', position: 3, permissions: '0' }, guild);
const muter = createRole({ id: '541738403230777355', position: 4, permissions: permissions(PermissionFlagsBits.MuteMembers) }, guild);
const mover = createRole({ id: '541738403230777356', position: 4, permissions: permissions(PermissionFlagsBits.MoveMembers) }, guild);
const manager = createRole({ id: '541738403230777357', position: 4, permissions: permissions(PermissionFlagsBits.ManageGuild) }, guild);
const roleManager = createRole(
	{ id: '541738403230777358', position: 4, permissions: permissions(PermissionFlagsBits.ManageRoles | PermissionFlagsBits.ManageChannels) },
	guild
);
const top = createRole({ id: '541738403230777359', position: 9, permissions: permissions(PermissionFlagsBits.ManageRoles) }, guild);

const member = (id: string, roles: string[]) => {
	const value = createGuildMember({ user: createUser({ id }) as any, roles }, guild);
	guild.members.cache.set(id, value);
	return value;
};

let settings: any;
const action = getAction(TypeVariation.RestrictedEmbed);

async function load(file: string, name: string) {
	const path = resolve(file);
	const [Command] = Object.values(await import(path)) as any[];
	const command = new Command({ name, path, root: resolve('src/commands'), store: commands }, {});
	commands.set(name, command);
	for (const alias of command.aliases) commands.aliases.set(alias, command);
	return command;
}

beforeAll(async () => {
	await container.i18n.init();
	await load('src/commands/Moderation/voicekick.ts', 'voicekick');
	await load('src/commands/Moderation/voice.ts', 'voice');
	await load('src/commands/Moderation/moderation-role.ts', 'moderation-role');
	await load('src/commands/Management/roles.ts', 'roles');
	await load('src/commands/Management/setup.ts', 'setup');

	const store = container.stores.get('preconditions');
	await store.insert(new UserPrecondition({ name: 'Enabled', path: 'Enabled', root: '', store } as any, { position: 10 }));
});

beforeEach(() => {
	deleteSettingsCached(guild);
	settings = { ...getDefaultGuildSettings(), id: guild.id };
	(container as any).prisma = { guild: { findUnique: () => Promise.resolve(settings), update: vi.fn() } };
	vi.spyOn(guild.members, 'fetchMe').mockResolvedValue(member('6', [top.id]));
	vi.spyOn(guild.members, 'fetch').mockImplementation(((id: string) => Promise.resolve(guild.members.cache.get(id))) as any);
});

afterAll(() => client.guilds.cache.delete(guild.id));

function interaction(author: ReturnType<typeof member>, options: Record<string, unknown>) {
	const get = (name: string) => options[name] ?? null;
	return {
		guild,
		guildId: guild.id,
		channelId: '1',
		member: author,
		user: author.user,
		locale: 'en-US',
		guildLocale: 'en-US',
		options: { getInteger: get, getRole: get, getSubcommand: () => options.subcommand },
		deferReply: vi.fn(),
		editReply: vi.fn(),
		reply: vi.fn()
	} as any;
}

describe('voice kick', () => {
	const command = () => commands.get('voicekick') as any;
	const run = (roles: string[]) => (commands.get('voice') as any).chatInputRun(interaction(member('3', roles), { subcommand: 'kick' }));

	beforeEach(() => {
		vi.spyOn(command(), 'chatInputRun').mockResolvedValue(null);
		vi.spyOn(command().preconditions, 'chatInputRun').mockResolvedValue({ isErr: () => false });
	});

	test('GIVEN a member with only Mute Members THEN it is refused', async () => {
		await expect(run([muter.id])).rejects.toContain("You're missing: Move Members");
		expect(command().chatInputRun).not.toHaveBeenCalled();
	});

	test('GIVEN a member with Move Members THEN it runs', async () => {
		await run([muter.id, mover.id]);
		expect(command().chatInputRun).toHaveBeenCalledOnce();
	});

	test('GIVEN the subcommand is disabled in the server THEN it is refused', async () => {
		settings.disabledCommands = ['voicekick'];
		await expect(run([muter.id, mover.id])).rejects.toMatchObject({ context: { silent: true } });
		expect(command().chatInputRun).not.toHaveBeenCalled();
	});
});

test('GIVEN a denied slash command THEN the member gets a reply', async () => {
	const listener = new DeniedListener({ name: 'chatInputCommandDenied', path: '', root: '', store: container.stores.get('listeners') } as any);
	const value = interaction(member('3', []), {});
	await listener.run(new UserError({ identifier: 'preconditions:guildOnly' }), { interaction: value, command: commands.get('voice') } as any);
	expect(value.reply).toHaveBeenCalledOnce();
});

test('GIVEN registered slash commands THEN `role` still opens the public roles', () => {
	// The framework does this with the name of every registered slash command:
	commands.aliases.set('role', commands.get('moderation-role')!);

	new RegisteredListener({ name: 'x', path: '', root: '', store: container.stores.get('listeners') } as any).run();
	expect(commands.get('role')!.name).toBe('roles');
});

describe('setup', () => {
	let updateChannels: MockInstance;

	const run = async (author: ReturnType<typeof member>, role: unknown = null) => {
		const value = interaction(author, { type: TypeVariation.RestrictedEmbed, role });
		await (commands.get('setup') as any).chatInputRun(value);
		return value.editReply.mock.calls[0][0].content as string;
	};

	beforeEach(() => {
		settings.rolesRestrictedEmbed = previous.id;
		updateChannels = vi.spyOn(action, 'updateChannelsOverrides').mockReset().mockResolvedValue(undefined);
	});

	test.each([null, next])('GIVEN a member with only Manage Server THEN it is refused before any change', async (role) => {
		await expect(run(member('3', [manager.id]), role)).rejects.toContain("You're missing: Manage Channels and Manage Roles");
		expect(updateChannels).not.toHaveBeenCalled();
		expect(settings.rolesRestrictedEmbed).toBe(previous.id);
	});

	test('GIVEN restricted members THEN they move to the new role, and undoing lifts it', async () => {
		settings.stickyRoles = [
			{ user: '4', roles: [previous.id, other.id] },
			{ user: '99', roles: [previous.id] }
		];
		const restricted = member('4', [previous.id, other.id]);
		const edit = vi.spyOn(restricted, 'edit').mockResolvedValue(restricted);

		await expect(run(member('3', [roleManager.id]), next)).resolves.not.toContain('could not');
		expect(edit.mock.calls[0][0].roles).toEqual([other.id, next.id]);

		const current = await readSettings(guild);
		expect(current.rolesRestrictedEmbed).toBe(next.id);
		expect(current.stickyRoles).toEqual([
			{ user: '4', roles: [next.id, other.id] },
			{ user: '99', roles: [next.id] }
		]);

		const moved = member('4', [next.id, other.id]);
		const remove = vi.spyOn(GuildMemberRoleManager.prototype, 'remove').mockResolvedValue(moved);
		await (action as any).handleUndoPre(guild, { userId: '4', reason: 'Expired', moderatorId: '6' }, {});
		expect(remove.mock.calls[0][0]).toBe(next);
		expect((await readSettings(guild)).stickyRoles[0]).toEqual({ user: '4', roles: [other.id] });
	});

	test('GIVEN a member that cannot be moved THEN it is reported', async () => {
		settings.stickyRoles = [{ user: '4', roles: [previous.id] }];
		vi.spyOn(member('4', [previous.id]), 'edit').mockRejectedValue(new Error('Missing Permissions'));
		await expect(run(member('3', [roleManager.id]), next)).resolves.toContain('could not move 1');
	});

	test('GIVEN a role in use and shared with another restriction THEN it is refused', async () => {
		settings.rolesRestrictedEmoji = previous.id;
		settings.stickyRoles = [{ user: '4', roles: [previous.id] }];
		await expect(run(member('3', [roleManager.id]), next)).rejects.toMatchObject({
			identifier: 'commands/moderation:setupRestrictionRoleShared'
		});
		expect(settings.rolesRestrictedEmbed).toBe(previous.id);
	});
});
