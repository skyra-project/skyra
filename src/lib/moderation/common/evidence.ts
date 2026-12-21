import type { ModerationManager } from '#lib/moderation/managers/ModerationManager';
import type { EmbedBuilder } from '@discordjs/builders';
import { FetchResultTypes, fetch } from '@sapphire/fetch';
import { container } from '@sapphire/framework';
import { tryParseURL } from '@sapphire/utilities';
import { AttachmentBuilder, type Message } from 'discord.js';
import { extname } from 'node:path';

/** The largest file Discord lets bots upload in any server. */
export const MaximumEvidenceSize = 10 * 1024 * 1024;

/**
 * Downloads the evidence of a case if it came from a slash command, as Discord deletes those files after a while.
 * @returns The file to upload, or `null` if the image does not need it or could not be downloaded.
 */
export async function fetchEphemeralEvidence(entry: ModerationManager.Entry) {
	const url = tryParseURL(entry.imageURL ?? '');
	if (!url?.pathname.startsWith('/ephemeral-attachments/')) return null;

	try {
		const file = await fetch(url, FetchResultTypes.Buffer);
		return new AttachmentBuilder(file, { name: `evidence${extname(url.pathname)}` });
	} catch (error) {
		container.logger.error(`Failed to download the evidence for case ${entry.id} in ${entry.guild.id}:`, error);
		return null;
	}
}

/**
 * Points the embed to the image uploaded in the log message, otherwise Discord shows it a second time as a file.
 */
export function reuseUploadedEvidence(embed: EmbedBuilder, previous: Message) {
	const current = tryParseURL(embed.data.image?.url ?? '');
	const uploaded = tryParseURL(previous.embeds[0]?.image?.url ?? '');
	if (!current || current.pathname !== uploaded?.pathname) return;

	const name = /^\/attachments\/(\d+)\/\d+\/(evidence\.\w+)$/.exec(current.pathname);
	if (name?.[1] === previous.channelId) embed.setImage(`attachment://${name[2]}`);
}
