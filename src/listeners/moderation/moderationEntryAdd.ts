import { writeSettings } from '#lib/database';
import type { ModerationManager } from '#lib/moderation';
import { fetchEphemeralEvidence, getEmbed, getUndoTaskName } from '#lib/moderation/common';
import { isUnknownChannel, resolveOnErrorCodes } from '#utils/common';
import { getModeration } from '#utils/functions';
import type { EmbedBuilder } from '@discordjs/builders';
import { canSendAttachments, canSendEmbeds, type GuildTextBasedChannelTypes } from '@sapphire/discord.js-utilities';
import { Listener } from '@sapphire/framework';
import { fetchT } from '@sapphire/plugin-i18next';
import { isNullishOrZero } from '@sapphire/utilities';
import { RESTJSONErrorCodes, type AttachmentBuilder } from 'discord.js';

export class UserListener extends Listener {
	public run(entry: ModerationManager.Entry) {
		return Promise.all([this.sendMessage(entry), this.scheduleDuration(entry)]);
	}

	private async sendMessage(entry: ModerationManager.Entry) {
		const moderation = getModeration(entry.guild);
		const channel = await moderation.fetchChannel();
		if (channel === null || !canSendEmbeds(channel)) return;

		const t = await fetchT(entry.guild);
		const embed = await getEmbed(t, entry);
		const evidence = canSendAttachments(channel) ? await fetchEphemeralEvidence(entry) : null;
		if (evidence) embed.setImage(`attachment://${evidence.name}`);

		try {
			const message = await this.sendEmbed(channel, embed, evidence).catch((error) => {
				if (!evidence || isUnknownChannel(error)) throw error;

				// The file may be what failed, and the case matters more than its evidence:
				this.container.logger.error(`Failed to upload the evidence for case ${entry.id} in ${entry.guild.id}:`, error);
				embed.setImage(entry.imageURL);
				return this.sendEmbed(channel, embed);
			});

			const imageURL = message?.embeds[0]?.image?.url;
			if (evidence && imageURL) await this.saveEvidence(entry, imageURL);
		} catch (error) {
			if (isUnknownChannel(error)) await writeSettings(entry.guild, { channelsLogsModeration: null });
			else this.container.logger.error(`Failed to log case ${entry.id} in ${entry.guild.id}:`, error);
		}
	}

	private sendEmbed(channel: GuildTextBasedChannelTypes, embed: EmbedBuilder, evidence: AttachmentBuilder | null = null) {
		return resolveOnErrorCodes(
			channel.send({ embeds: [embed], files: evidence ? [evidence] : [] }),
			RESTJSONErrorCodes.MissingAccess,
			RESTJSONErrorCodes.MissingPermissions
		);
	}

	/** Saves the uploaded image without `edit`, which would edit the log message that was just sent. */
	private async saveEvidence(entry: ModerationManager.Entry, imageURL: string) {
		await this.container.prisma.moderation.updateMany({ where: { caseId: entry.id, guildId: entry.guild.id }, data: { imageURL } });
		entry.patch({ imageURL });
	}

	private async scheduleDuration(entry: ModerationManager.Entry) {
		if (isNullishOrZero(entry.duration)) return;

		const taskName = getUndoTaskName(entry.type);
		if (taskName === null) return;

		await this.container.schedule
			.add(taskName, entry.expiresTimestamp!, {
				catchUp: true,
				data: {
					caseID: entry.id,
					userID: entry.userId,
					guildID: entry.guild.id,
					// @ts-expect-error complex types
					type: entry.type,
					duration: entry.duration,
					extraData: entry.extraData
				}
			})
			.catch((error) => this.container.logger.fatal(error));
	}
}
