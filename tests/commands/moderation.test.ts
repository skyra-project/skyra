import { container } from '@sapphire/framework';
import { SlashCommandBuilder, type RESTPostAPIChatInputApplicationCommandsJSONBody } from 'discord.js';
import { readdir } from 'node:fs/promises';
import { basename, resolve } from 'node:path';
import type { ModerationCommand } from '#lib/moderation';
import { client, commands, createGuild, createGuildMember, createRole, createUser } from '../mocks/MockInstances.js';

const settings = {
	messagesModerationMessageDisplay: true,
	messagesModerationReasonDisplay: true,
	messagesModeratorNameDisplay: true,
	messagesModerationDm: false
};
vi.mock('#lib/database', async (original) => ({ ...(await original<object>()), readSettings: () => Promise.resolve(settings) }));

const registered = new Map<string, RESTPostAPIChatInputApplicationCommandsJSONBody>();

async function load(directory: string) {
	const root = resolve(directory);
	for (const file of await readdir(root)) {
		if (!file.endsWith('.ts')) continue;

		const name = basename(file, '.ts');
		const [Command] = Object.values(await import(resolve(root, file))) as any[];
		const command = new Command({ name, path: resolve(root, file), root, store: commands }, {});
		commands.set(command.name, command);
		for (const alias of command.aliases) commands.aliases.set(alias, command);
	}
}

beforeAll(async () => {
	await container.i18n.init();
	await load('src/commands/Moderation');
	await load('src/commands/Moderation/Restriction');
	await load('src/commands/Management');

	for (const command of commands.values()) {
		void command.registerApplicationCommands?.({
			registerChatInputCommand: (cb: (builder: SlashCommandBuilder) => SlashCommandBuilder) => {
				const data = cb(new SlashCommandBuilder()).toJSON();
				registered.set(data.name, data);
			},
			registerContextMenuCommand: vi.fn()
		} as any);
	}
});

const names = (options: readonly { name: string }[] = []) => options.map((option) => option.name);
const shared = ['reason', 'dm', 'anonymous', 'evidence'];

describe('moderation slash commands', () => {
	test.each([
		['ban', ['user', 'delete-messages', 'duration', ...shared]],
		['unban', ['user', ...shared]],
		['softban', ['user', 'delete-messages', ...shared]],
		['kick', ['user', ...shared]],
		['timeout', ['user', 'duration', ...shared]],
		['untimeout', ['user', ...shared]],
		['warn', ['user', ...shared]],
		['unmute', ['user', ...shared]],
		['nickname', ['user', 'nickname', 'duration', ...shared]],
		['mute', []]
	])('GIVEN %s THEN registers its options', (name, expected) => {
		expect(names(registered.get(name)!.options)).toEqual(expected);
	});

	test.each([
		['voice', { mute: ['user', 'duration', ...shared], unmute: ['user', ...shared], kick: ['user', ...shared] }],
		['role', { add: ['user', 'role', 'duration', ...shared], remove: ['user', 'role', 'duration', ...shared] }],
		[
			'restrict',
			Object.fromEntries(['attachment', 'embed', 'emoji', 'reaction', 'voice'].map((type) => [type, ['user', 'duration', ...shared]]))
		],
		['unrestrict', Object.fromEntries(['attachment', 'embed', 'emoji', 'reaction', 'voice'].map((type) => [type, ['user', ...shared]]))],
		['setup', { 'restriction-role': ['type', 'role'] }]
	])('GIVEN %s THEN registers its subcommands', (name, expected) => {
		const options = registered.get(name)!.options as any[];
		expect(Object.fromEntries(options.map((option) => [option.name, names(option.options)]))).toEqual(expected);
	});

	test('GIVEN any command THEN it is limited to members with a permission', () => {
		for (const command of registered.values()) expect(command.default_member_permissions, command.name).toBeTruthy();
	});
});

test('GIVEN the role message alias THEN it still opens the public roles', () => {
	expect(commands.get('role')!.name).toBe('roles');
});

describe('moderation slash command execution', () => {
	const guild = createGuild({ id: '1', owner_id: '2' });
	createRole({ id: guild.id }, guild);
	const low = createRole({ id: '10', position: 1 }, guild);
	const middle = createRole({ id: '11', position: 2 }, guild);
	const high = createRole({ id: '12', position: 3 }, guild);
	const member = (id: string, roles: string[]) => {
		const value = createGuildMember({ user: createUser({ id }) as any, roles }, guild);
		guild.members.cache.set(id, value);
		return value;
	};
	const moderator = member('3', [middle.id]);
	const target = member('4', [low.id]);
	const superior = member('5', [middle.id]);

	function interaction(options: Record<string, unknown>) {
		const get = (name: string) => options[name] ?? null;
		return {
			guild,
			guildId: guild.id,
			member: moderator,
			user: moderator.user,
			locale: 'en-US',
			guildLocale: 'en-US',
			options: { getUser: get, getString: get, getBoolean: get, getAttachment: get, getRole: get, getSubcommand: get },
			deferReply: vi.fn(),
			editReply: vi.fn(),
			reply: vi.fn()
		} as any;
	}

	const get = (name: string) => commands.get(name) as unknown as ModerationCommand<any, any>;
	let apply: ReturnType<typeof vi.fn>;

	beforeEach(() => {
		settings.messagesModerationMessageDisplay = true;
		vi.spyOn(guild.members, 'fetchMe').mockResolvedValue(member('6', [high.id]));
		vi.spyOn(guild.members, 'fetch').mockImplementation(((id: string) => Promise.resolve(guild.members.cache.get(id))) as any);
		(container as any).prisma = { user: { fetchModerationDirectMessageEnabled: () => Promise.resolve(true) } };
		apply = vi.fn().mockResolvedValue({ id: 7, reason: 'Spam' });
		(get('warn') as any).action.apply = apply;
	});

	afterAll(() => client.guilds.cache.delete(guild.id));

	test('GIVEN options THEN they reach the action', async () => {
		const run = interaction({ user: target.user, reason: 'Spam', dm: true, anonymous: true });
		await get('warn').chatInputRun(run);

		const [, options, data] = apply.mock.calls[0];
		expect(options).toMatchObject({ user: target.user, moderator: moderator.user, reason: 'Spam', duration: null, imageURL: null });
		expect(data).toMatchObject({ sendDirectMessage: true, moderator: null });
		expect(run.editReply.mock.calls[0][0].content).toContain('Created case 7');
	});

	test('GIVEN no options THEN the server settings decide the DM', async () => {
		await get('warn').chatInputRun(interaction({ user: target.user }));
		expect(apply.mock.calls[0][2]).toMatchObject({ sendDirectMessage: false, moderator: moderator.user });
	});

	test('GIVEN hidden moderation messages THEN the reply is ephemeral', async () => {
		settings.messagesModerationMessageDisplay = false;
		const run = interaction({ user: target.user });
		await get('warn').chatInputRun(run);
		expect(run.deferReply).toHaveBeenCalledWith({ flags: 64 });
	});

	test('GIVEN a target with an equal role THEN it is refused', async () => {
		await expect(get('warn').chatInputRun(interaction({ user: superior.user }))).rejects.toContain('higher than or equal to yours');
		expect(apply).not.toHaveBeenCalled();
	});

	test('GIVEN a timeout over 28 days THEN it is refused before replying', async () => {
		const run = interaction({ user: target.user, duration: '29d' });
		await expect(get('timeout').chatInputRun(run)).rejects.toBeTypeOf('string');
		expect(run.deferReply).not.toHaveBeenCalled();
	});

	test('GIVEN evidence that is not an image THEN it is refused', async () => {
		const evidence = { contentType: 'text/plain', url: 'https://example.com/a.txt', width: null, height: null };
		await expect(get('warn').chatInputRun(interaction({ user: target.user, evidence }))).rejects.toContain('must be an image');
	});

	test('GIVEN a role as high as the moderator THEN role add is refused', async () => {
		await expect(get('addrole').chatInputRun(interaction({ user: target.user, role: middle }))).rejects.toContain(
			'higher than or equal to yours'
		);
	});
});
