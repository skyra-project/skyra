import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedUserLanguageT } from '#lib/i18n/translate';
import {
	GuildLockdownPermissions,
	deleteLockdown,
	endChannelLockdown,
	findChannelLockdown,
	findGuildLockdown,
	findInheritedLockdown,
	findThreadLockdown,
	getChannelLockdownPermissions,
	getEffectivePermissions,
	lockChannel,
	lockGuild,
	lockThread,
	runLockdownOperation,
	setThreadLocked,
	unlockChannel,
	unlockGuild,
	unlockInheritedChannel,
	type LockdownChannel,
	type LockdownThreadChannel
} from '#lib/moderation';
import { SkyraCommand } from '#lib/structures';
import { PermissionLevels, type GuildMessage } from '#lib/types';
import { PermissionsBits } from '#utils/bits';
import { minutes, months, seconds } from '#utils/common';
import { getCodeStyle, getLogPrefix, isGuildOwner, isModerator, promptConfirmation } from '#utils/functions';
import { assertMemberPermissions } from '#utils/moderation-utilities';
import { resolveTimeSpan } from '#utils/resolvers';
import { getTag } from '#utils/util';
import { ActionRowBuilder, ButtonBuilder } from '@discordjs/builders';
import { ApplyOptions } from '@sapphire/decorators';
import { canSendMessages } from '@sapphire/discord.js-utilities';
import { CommandOptionsRunTypeEnum, type ApplicationCommandRegistry } from '@sapphire/framework';
import { send } from '@sapphire/plugin-editable-commands';
import { applyLocalizedBuilder, createLocalizedChoice, type TFunction } from '@sapphire/plugin-i18next';
import { isNullish, type Awaitable } from '@sapphire/utilities';
import {
	ButtonStyle,
	ChannelType,
	ComponentType,
	DiscordAPIError,
	InteractionContextType,
	MessageFlags,
	PermissionFlagsBits,
	RESTJSONErrorCodes,
	TimestampStyles,
	channelMention,
	time,
	type GuildMember,
	type Role,
	type Snowflake,
	type User
} from 'discord.js';

const Root = LanguageKeys.Commands.Lockdown;
const DurationRange = { minimum: seconds(30), maximum: months(1) };
const Actions = ['lock', 'unlock'] as const;

@ApplyOptions<SkyraCommand.Options>({
	aliases: [...Actions],
	description: LanguageKeys.Commands.Moderation.LockdownDescription,
	detailedDescription: LanguageKeys.Commands.Moderation.LockdownExtended,
	permissionLevel: PermissionLevels.Moderator,
	runIn: [CommandOptionsRunTypeEnum.GuildAny]
})
export class UserCommand extends SkyraCommand {
	public override registerApplicationCommands(registry: ApplicationCommandRegistry) {
		registry.registerChatInputCommand((builder) =>
			applyLocalizedBuilder(builder, Root.Name, Root.Description)
				.setContexts(InteractionContextType.Guild)
				.setDefaultMemberPermissions(PermissionFlagsBits.ManageChannels | PermissionFlagsBits.ManageRoles)
				.addStringOption((option) =>
					applyLocalizedBuilder(option, Root.Action)
						.setRequired(true)
						.addChoices(
							createLocalizedChoice(Root.ActionLock, { value: 'lock' }),
							createLocalizedChoice(Root.ActionUnlock, { value: 'unlock' })
						)
				)
				.addRoleOption((option) => applyLocalizedBuilder(option, Root.Role))
				.addChannelOption((option) =>
					applyLocalizedBuilder(option, Root.Channel).addChannelTypes(
						ChannelType.GuildText,
						ChannelType.GuildAnnouncement,
						ChannelType.GuildForum,
						ChannelType.GuildMedia,
						ChannelType.GuildVoice,
						ChannelType.GuildStageVoice,
						ChannelType.GuildCategory,
						ChannelType.PublicThread,
						ChannelType.PrivateThread,
						ChannelType.AnnouncementThread
					)
				)
				.addStringOption((option) => applyLocalizedBuilder(option, Root.Duration).setMaxLength(50))
				.addBooleanOption((option) => applyLocalizedBuilder(option, Root.Global))
		);
	}

	public override async messageRun(message: GuildMessage, args: SkyraCommand.Args, context: SkyraCommand.RunContext) {
		const { t } = args;
		const name = Actions.find((action) => action === context.commandName) ?? (await args.pick('enum', { enum: [...Actions] }).catch(() => null));
		const role = await args.pick('roleName').catch(() => message.guild.roles.everyone);
		const channel = args.finished ? message.channel : await args.pick('textChannelName');
		if (channel.isThread()) this.#assertChannelAccess(t, message.member, message.channelId, channel);

		const action = name ?? (this.#isLocked(channel, role) ? 'unlock' : 'lock');
		if (action === 'unlock') {
			const content = await this.#runUnlock(t, message.author, channel, role, {
				hasAccess: isModerator,
				confirm: (content) => promptConfirmation(message, { content, allowedMentions: { parse: [] } })
			});
			return canSendMessages(message.channel) ? send(message, { content, allowedMentions: { parse: [] } }) : null;
		}

		const duration = args.finished ? null : await args.pick('timespan', DurationRange);
		const response = await send(message, t(Root.Locking, { channel: channelMention(channel.id) }));
		const content = await this.#run(t, channel, role, () => this.#lock(t, message.author, channel, role, duration));
		return response.edit({ content, allowedMentions: { parse: [] } });
	}

	public override async chatInputRun(interaction: SkyraCommand.ChatInputInteraction) {
		const t = getSupportedUserLanguageT(interaction);
		const { options, user, guild } = interaction;
		const action = options.getString('action', true);
		const role = options.getRole('role') ?? guild.roles.everyone;
		const duration = this.#resolveDuration(t, options.getString('duration'));

		// A channel is the narrower choice, so it wins if both are set:
		let channel = options.getChannel('channel') as LockdownChannel | LockdownThreadChannel | null;
		if (!channel && !options.getBoolean('global')) {
			channel = interaction.channel;
			if (!channel) throw t(Root.NotFound);
		}

		if (channel) this.#assertChannelAccess(t, interaction.member, interaction.channelId, channel);
		else this.#assertGuildAccess(t, interaction, role);

		await interaction.deferReply({ flags: MessageFlags.Ephemeral });
		const content =
			action === 'lock'
				? await this.#run(t, channel, role, () => this.#lock(t, user, channel, role, duration))
				: await this.#runUnlock(t, user, channel, role, {
						hasAccess: (member) => this.#hasChannelAccess(member, channel!),
						confirm: (content) => this.#confirm(t, interaction, content)
					});
		return interaction.editReply({ content, components: [] });
	}

	/** Asks a yes or no question in the reply. Not answering counts as a no. */
	async #confirm(t: TFunction, interaction: SkyraCommand.ChatInputInteraction, content: string) {
		const row = new ActionRowBuilder<ButtonBuilder>().addComponents(
			new ButtonBuilder().setCustomId('unlock').setLabel(t(Root.ActionUnlock)).setStyle(ButtonStyle.Danger),
			new ButtonBuilder().setCustomId('cancel').setLabel(t(Root.Cancel)).setStyle(ButtonStyle.Secondary)
		);
		const response = await interaction.editReply({ content, components: [row] });
		const button = await response.awaitMessageComponent({ componentType: ComponentType.Button, time: minutes(1) }).catch(() => null);
		await button?.deferUpdate();
		return button?.customId === 'unlock';
	}

	#resolveDuration(t: TFunction, parameter: string | null) {
		if (isNullish(parameter)) return null;
		return resolveTimeSpan(parameter, DurationRange)
			.mapErr((key) => t(key, { parameter, ...DurationRange }))
			.unwrapRaw();
	}

	/**
	 * Discord only checks the command's permissions in the channel it was used in, and those don't include managing threads.
	 */
	#assertChannelAccess(t: TFunction, member: GuildMember, currentId: Snowflake, channel: LockdownChannel | LockdownThreadChannel) {
		if (channel.id === currentId && !channel.isThread()) return;
		if (!this.#hasChannelAccess(member, channel)) throw t(Root.ChannelMissingPermissions, { channel: channelMention(channel.id) });
	}

	#hasChannelAccess(member: GuildMember, channel: LockdownChannel | LockdownThreadChannel) {
		const manage = channel.isThread() ? PermissionFlagsBits.ManageThreads : PermissionFlagsBits.ManageChannels | PermissionFlagsBits.ManageRoles;
		return channel.permissionsFor(member).has(PermissionFlagsBits.ViewChannel | manage);
	}

	/** Locking the server edits the role itself, so it needs what Discord asks for that. */
	#assertGuildAccess(t: TFunction, interaction: SkyraCommand.ChatInputInteraction, role: Role) {
		assertMemberPermissions(interaction, PermissionFlagsBits.ManageRoles);
		if (role.id === interaction.guildId || isGuildOwner(interaction.member)) return;
		if (role.position >= interaction.member.roles.highest.position) throw t(Root.GuildRoleTooHigh);
	}

	/**
	 * Unlocks the target. A channel that is locked without Skyra knowing about it may be like that on purpose, or since
	 * before lockdowns were stored, so that needs a confirmation.
	 */
	async #runUnlock(
		t: TFunction,
		user: User,
		channel: LockdownChannel | LockdownThreadChannel | null,
		role: Role,
		{ hasAccess, confirm }: UnlockPrompt
	) {
		// If somebody else unlocks it first, there will be no lockdown left when it is this one's turn:
		const known =
			channel !== null &&
			!channel.isThread() &&
			(findChannelLockdown(channel, role) ?? (await findInheritedLockdown(channel, role).catch(() => null))) !== null;
		const content = await this.#run(t, channel, role, () => this.#unlock(t, user, channel, role, known ? 'ignore' : 'ask'));
		if (content !== null) return content;

		const context = { channel: channelMention(channel!.id), role: role.toString() };
		const checkAccess = async () => {
			const member = await role.guild.members.fetch(user.id).catch(() => null);
			return member === null ? false : hasAccess(member);
		};

		// The server may let members without the usual permissions use the command, so only losing them matters:
		const hadAccess = await checkAccess();
		if (!(await confirm(t(Root.ChannelUnlockConfirm, context)))) return t(Root.ChannelUnlockCancelled, context);
		if (hadAccess && !(await checkAccess())) return t(Root.ChannelMissingPermissions, context);
		return (await this.#run(t, channel, role, () => this.#unlock(t, user, channel, role, 'reset')))!;
	}

	/** Runs an action, turning the errors from Discord into a message. */
	async #run<T extends string | null>(
		t: TFunction,
		channel: LockdownChannel | LockdownThreadChannel | null,
		role: Role,
		action: () => Promise<T>
	): Promise<T | string> {
		try {
			return await runLockdownOperation(role.guild, channel ?? role, action);
		} catch (error) {
			if (!(error instanceof DiscordAPIError)) throw error;
			if (error.code === RESTJSONErrorCodes.UnknownChannel || error.code === RESTJSONErrorCodes.UnknownRole) return t(Root.NotFound);

			this.container.logger.error(`${getLogPrefix(this)} ${getCodeStyle(error.code)} ${error.message} ${error.url}`);
			return t(Root.Failed);
		}
	}

	#isLocked(channel: LockdownChannel | LockdownThreadChannel, role: Role) {
		if (channel.isThread()) return channel.locked ?? false;
		return channel.permissionOverwrites.cache.get(role.id)?.deny.has(PermissionFlagsBits.SendMessages) ?? false;
	}

	#lock(t: TFunction, user: User, channel: LockdownChannel | LockdownThreadChannel | null, role: Role, duration: number | null) {
		if (!channel) return this.#lockGuild(t, user, role, duration);
		return channel.isThread() ? this.#lockThread(t, user, channel, duration) : this.#lockChannel(t, user, channel, role, duration);
	}

	#unlock(
		t: TFunction,
		user: User,
		channel: LockdownChannel | LockdownThreadChannel | null,
		role: Role,
		unknown: UnknownLockdown
	): Promise<string | null> {
		if (!channel) return this.#unlockGuild(t, user, role);
		return channel.isThread() ? this.#unlockThread(t, user, channel) : this.#unlockChannel(t, user, channel, role, unknown);
	}

	async #lockGuild(t: TFunction, user: User, role: Role, duration: number | null) {
		const context = { role: role.toString() };
		if (role.permissions.has(PermissionFlagsBits.Administrator)) return t(Root.RoleAdministrator, context);

		const { everyone } = role.guild.roles;
		const current = role.permissions.bitfield & GuildLockdownPermissions;
		const inherited = role.id === everyone.id ? 0n : everyone.permissions.bitfield & GuildLockdownPermissions;
		if ((current & ~inherited) === 0n) return t(inherited === 0n ? Root.GuildAlreadyLocked : Root.GuildEveryone, context);

		const me = await role.guild.members.fetchMe();
		if (!me.permissions.has(PermissionFlagsBits.ManageRoles) || !role.editable) return t(Root.GuildUnmanageable, context);

		// Discord only lets Skyra give the permissions it has, so it can't depend on the ones it is about to remove:
		const own = me.roles.cache.filter((entry) => entry.id !== role.id).reduce((bits, entry) => bits | entry.permissions.bitfield, 0n);
		const missing = (own & PermissionFlagsBits.Administrator) === 0n ? current & ~own : 0n;
		if (missing !== 0n) return t(Root.MissingOwnPermissions, { missing: PermissionsBits.toArray(missing) });

		await lockGuild(role, user.id, duration, t(Root.AuditLogLock, { user: getTag(user) }));
		const content = duration ? t(Root.GuildLockedUntil, { ...context, date: this.#formatEnd(duration) }) : t(Root.GuildLocked, context);
		const lines = [content, t(Root.GuildNote, context)];
		const roles = this.#getOtherTalkingRoles(role);
		if (roles.length > 0) lines.push(t(Root.GuildOtherRoles, { roles }));
		return lines.join('\n');
	}

	/** Gets the roles that let their members talk when `role` can't, which Discord gives to new roles by default. */
	#getOtherTalkingRoles(role: Role) {
		const roles = [...role.guild.roles.cache.values()]
			.filter((other) => other.id !== role.id && isNullish(other.tags?.botId) && other.permissions.any(GuildLockdownPermissions))
			.sort((a, b) => b.position - a.position)
			.map((other) => other.toString());
		return roles.length > 10 ? [...roles.slice(0, 10), `+${roles.length - 10}`] : roles;
	}

	async #unlockGuild(t: TFunction, user: User, role: Role) {
		const context = { role: role.toString() };
		const entry = findGuildLockdown(role);
		if (!entry) return t(Root.GuildNotLocked, context);

		const me = await role.guild.members.fetchMe();
		if (!me.permissions.has(PermissionFlagsBits.ManageRoles) || !role.editable) return t(Root.GuildUnmanageable, context);

		const unlocked = await unlockGuild(role, entry.data, t(Root.AuditLogUnlock, { user: getTag(user) }));
		await deleteLockdown(entry);
		return t(unlocked ? Root.GuildUnlocked : Root.GuildNotLocked, context);
	}

	async #lockChannel(t: TFunction, user: User, channel: LockdownChannel, role: Role, duration: number | null) {
		const context = { channel: channelMention(channel.id), role: role.toString() };
		if (role.permissions.has(PermissionFlagsBits.Administrator)) return t(Root.RoleAdministrator, context);

		const permissions = getChannelLockdownPermissions(channel);
		const effective = getEffectivePermissions(channel, role) & permissions;
		if (effective === 0n) return t(Root.ChannelAlreadyLocked, context);

		const me = await channel.guild.members.fetchMe();
		if (!this.#isManageable(channel)) return t(Root.ChannelUnmanageable, context);

		// Discord only lets Skyra change the permissions it has in the server. Its invite does not ask for all of these, so
		// the ones it lacks are left alone, as long as it can stop the role from talking:
		const applied = me.permissions.has(PermissionFlagsBits.Administrator) ? permissions : permissions & me.permissions.bitfield;
		const skipped = PermissionsBits.toArray(effective & ~applied);
		if ((applied & PermissionFlagsBits.SendMessages) === 0n) return t(Root.MissingOwnPermissions, { missing: ['SendMessages'] });
		if ((effective & applied) === 0n) return t(Root.MissingOwnPermissions, { missing: skipped });

		await lockChannel(channel, role, me, applied, user.id, duration, t(Root.AuditLogLock, { user: getTag(user) }));
		const content = duration ? t(Root.ChannelLockedUntil, { ...context, date: this.#formatEnd(duration) }) : t(Root.ChannelLocked, context);

		const lines = [content];
		if (channel.type === ChannelType.GuildCategory) lines.push(t(Root.CategoryNote));
		if (skipped.length > 0) lines.push(t(Root.ChannelSkipped, { role: context.role, missing: skipped }));
		return lines.join('\n');
	}

	async #unlockChannel(t: TFunction, user: User, channel: LockdownChannel, role: Role, unknown: UnknownLockdown) {
		const context = { channel: channelMention(channel.id), role: role.toString() };
		const me = await channel.guild.members.fetchMe();
		if (!this.#isManageable(channel)) return t(Root.ChannelUnmanageable, context);

		const own = findChannelLockdown(channel, role);
		// The category stays locked, along with the rest of its channels:
		const entry = own ?? (await findInheritedLockdown(channel, role));
		if (!entry && unknown !== 'reset') {
			return unknown === 'ask' && this.#isLocked(channel, role) ? null : t(Root.ChannelNotLocked, context);
		}

		// Somebody locked it while the question was open, which is not what was confirmed:
		if (entry && unknown === 'reset') return t(Root.ChannelUnlockChanged, context);

		const reason = t(Root.AuditLogUnlock, { user: getTag(user) });
		if (!own) {
			const unlocked = await (entry
				? unlockInheritedChannel(channel, role, me, entry, reason)
				: unlockChannel(channel, role, me, null, reason));
			return t(unlocked ? Root.ChannelUnlocked : Root.ChannelNotLocked, context);
		}

		const { unlocked, failed, opened } = await endChannelLockdown(channel, role, me, own.data, reason);
		await deleteLockdown(own);

		const lines = [t(unlocked ? Root.ChannelUnlocked : Root.ChannelNotLocked, context)];
		if (failed.length > 0) lines.push(t(Root.CategoryFailed, { channels: failed.map((channel) => channelMention(channel.id)) }));
		if (opened.length > 0) lines.push(t(Root.CategoryOpened, { channels: opened.map((channel) => channelMention(channel.id)) }));
		return lines.join('\n');
	}

	async #lockThread(t: TFunction, user: User, channel: LockdownThreadChannel, duration: number | null) {
		// Threads have no permissions of their own, they are locked for everyone:
		const context = { channel: channelMention(channel.id), role: channel.guild.roles.everyone.toString() };
		if (channel.locked) return t(Root.ChannelAlreadyLocked, context);

		await channel.guild.members.fetchMe();
		if (!channel.manageable) return t(Root.ChannelUnmanageable, context);

		await lockThread(channel, user.id, duration, t(Root.AuditLogLock, { user: getTag(user) }));
		return duration ? t(Root.ChannelLockedUntil, { ...context, date: this.#formatEnd(duration) }) : t(Root.ChannelLocked, context);
	}

	async #unlockThread(t: TFunction, user: User, channel: LockdownThreadChannel) {
		const context = { channel: channelMention(channel.id), role: channel.guild.roles.everyone.toString() };
		const entry = findThreadLockdown(channel);
		if (!channel.locked) {
			await deleteLockdown(entry);
			return t(Root.ChannelNotLocked, context);
		}

		await channel.guild.members.fetchMe();
		if (!channel.manageable) return t(Root.ChannelUnmanageable, context);

		await setThreadLocked(channel, false, t(Root.AuditLogUnlock, { user: getTag(user) }));
		await deleteLockdown(entry);
		return t(Root.ChannelUnlocked, context);
	}

	#isManageable(channel: LockdownChannel) {
		return channel.manageable && channel.permissionsFor(channel.guild.members.me!).has(PermissionFlagsBits.ManageRoles);
	}

	#formatEnd(duration: number) {
		return time(seconds.fromMilliseconds(Date.now() + duration), TimestampStyles.ShortDateTime);
	}
}

/** What to do with a channel that Skyra has no stored lockdown for. */
type UnknownLockdown = 'ignore' | 'ask' | 'reset';

interface UnlockPrompt {
	/** Whether the member may unlock the channel, checked again once they confirm. */
	hasAccess: (member: GuildMember) => Awaitable<boolean>;
	confirm: (content: string) => Promise<boolean | null>;
}
