import { readSettings } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { isGuildMessage } from '#utils/common';
import { isModerator, sendLocalizedMessage } from '#utils/functions';
import { getDisplayPrefix, getMessageCommandRemovalDate } from '#utils/slash-commands';
import { Events, Listener } from '@sapphire/framework';
import type { Message } from 'discord.js';

export default class extends Listener<typeof Events.MentionPrefixOnly> {
	public async run(message: Message) {
		if (isGuildMessage(message)) {
			const settings = await readSettings(message.guild);
			if (settings.disabledChannels.includes(message.channel.id) && !(await isModerator(message.member))) return;
		}

		await sendLocalizedMessage(message, {
			key: LanguageKeys.Misc.MentionReminder,
			formatOptions: { prefix: getDisplayPrefix(), date: getMessageCommandRemovalDate() }
		});
	}
}
