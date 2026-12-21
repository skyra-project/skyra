import { LanguageKeys } from '#lib/i18n/languageKeys';
import type { SkyraArgs } from '#lib/structures';
import { hours } from '#utils/common';
import { getChatInputCommandName } from '#utils/slash-commands';
import { canSendMessages } from '@sapphire/discord.js-utilities';
import { Events, Listener, type Command, type MessageCommandSuccessPayload } from '@sapphire/framework';
import { RateLimitManager } from '@sapphire/ratelimits';
import { inlineCode, time, TimestampStyles } from 'discord.js';

const Root = LanguageKeys.Commands.Shared;

/** The day message commands stop working. */
const RemovalDate = new Date('2027-01-28T12:00:00Z');

/** The message commands whose slash command has a different name. */
const Replacements = new Map([
	['addrole', 'role add'],
	['mute', 'timeout'],
	['removerole', 'role remove'],
	['restrictattachment', 'restrict attachment'],
	['restrictembed', 'restrict embed'],
	['restrictemoji', 'restrict emoji'],
	['restrictreaction', 'restrict reaction'],
	['restrictvoice', 'restrict voice'],
	['setimagelogs', 'conf set'],
	['setmemberaddlogs', 'conf set'],
	['setmemberremovelogs', 'conf set'],
	['setmessagedeletelogs', 'conf set'],
	['setmessageupdatelogs', 'conf set'],
	['setmodlogs', 'conf set'],
	['unrestrictattachment', 'unrestrict attachment'],
	['unrestrictembed', 'unrestrict embed'],
	['unrestrictemoji', 'unrestrict emoji'],
	['unrestrictreaction', 'unrestrict reaction'],
	['unrestrictvoice', 'unrestrict voice'],
	['vmute', 'voice mute'],
	['voicekick', 'voice kick'],
	['vunmute', 'voice unmute']
]);

/** The message commands that will not have a slash command. */
const Removed = new Set([
	'c4',
	'create-mute',
	'escaperope',
	'help',
	'hungergames',
	'manage-command-auto-delete',
	'manage-command-channel',
	'permissionnodes',
	'setignorechannels',
	'setprefix',
	'tictactoe',
	'trivia',
	'vote'
]);

/** The message commands that already do nothing but point to their slash command. */
const Redirects = new Set(['case', 'info', 'permissions', 'snipe', 'whois']);

export class UserListener extends Listener<typeof Events.MessageCommandSuccess> {
	// One notice per channel and hour, so busy channels are not flooded:
	readonly #ratelimits = new RateLimitManager(hours(1), 1);

	public async run({ message, command, ...payload }: MessageCommandSuccessPayload) {
		const args = payload.args as SkyraArgs;
		// Commands with this flag, such as `prune`, were asked to leave no trace:
		if (args.getFlags('silent', 's')) return;
		if (!message.channel.isSendable() || !canSendMessages(message.channel)) return;

		const content = this.#getContent(command, args);
		if (!content) return;

		const ratelimit = this.#ratelimits.acquire(message.channelId);
		if (ratelimit.limited) return;

		ratelimit.consume();
		await message.channel.send({ content, allowedMentions: { parse: [] } });
	}

	#getContent(command: Command, { t }: SkyraArgs) {
		if (Redirects.has(command.name) || command.name.startsWith('automod-')) return null;

		const date = time(RemovalDate, TimestampStyles.LongDate);
		if (Removed.has(command.name)) return t(Root.SwitchNoticeRemoved, { date });

		const name = Replacements.get(command.name) ?? getChatInputCommandName(command);
		return name ? t(Root.SwitchNotice, { command: inlineCode(`/${name}`), date }) : null;
	}
}
