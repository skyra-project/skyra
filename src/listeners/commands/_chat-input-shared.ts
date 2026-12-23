import { getSupportedUserLanguageT } from '#lib/i18n/translate';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { UserError, type ChatInputCommandErrorPayload } from '@sapphire/framework';
import type { ChatInputSubcommandErrorPayload } from '@sapphire/plugin-subcommands';
import { MessageFlags } from 'discord.js';
import { flattenError, generateUnexpectedErrorMessage, resolveError } from './_shared.js';

export async function handleCommandError(
	error: unknown,
	payload: Pick<ChatInputCommandErrorPayload | ChatInputSubcommandErrorPayload, 'command' | 'interaction'>
) {
	const { interaction } = payload;
	const t = getSupportedUserLanguageT(interaction);
	const resolved = flattenError(payload.command, error);
	const content = isSilent(resolved)
		? t(LanguageKeys.Preconditions.DisabledGuild)
		: resolved
			? resolveError(t, resolved)
			: generateUnexpectedErrorMessage(interaction.user.id, payload.command, t, error);

	try {
		if (interaction.replied) await interaction.followUp({ content, flags: MessageFlags.Ephemeral });
		else if (interaction.deferred) await interaction.editReply({ content });
		else await interaction.reply({ content, flags: MessageFlags.Ephemeral });
	} catch {}
}

/** Messages can be ignored, but Discord shows an error to the user if an interaction is not replied to. */
function isSilent(error: UserError | string | null) {
	return error instanceof UserError && Boolean(Reflect.get(Object(error.context), 'silent'));
}
