import { readSettings } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedLanguageT, getSupportedUserLanguageT } from '#lib/i18n/translate';
import { getAction, type ActionByType, type GetContextType } from '#lib/moderation/actions';
import type { ModerationAction } from '#lib/moderation/actions/base/ModerationAction';
import { MaximumEvidenceSize } from '#lib/moderation/common/evidence';
import type { ModerationManager } from '#lib/moderation/managers/ModerationManager';
import { SkyraCommand } from '#lib/structures/commands/SkyraCommand';
import { PermissionLevels, type GuildMessage, type TypedT } from '#lib/types';
import { asc, floatPromise, seconds } from '#utils/common';
import { deleteMessage, getModeration, isGuildOwner } from '#utils/functions';
import type { TypeVariation } from '#utils/moderationConstants';
import { resolveTimeSpan } from '#utils/resolvers';
import { getImage, getTag, isUserSelf } from '#utils/util';
import { canSendAttachments, canSendEmbeds, isImageAttachment } from '@sapphire/discord.js-utilities';
import { CommandOptionsRunTypeEnum, type ApplicationCommandRegistry, type Awaitable } from '@sapphire/framework';
import { free, send } from '@sapphire/plugin-editable-commands';
import { applyLocalizedBuilder, type TFunction } from '@sapphire/plugin-i18next';
import { isNullishOrEmpty } from '@sapphire/utilities';
import {
	DiscordAPIError,
	InteractionContextType,
	MessageFlags,
	type Guild,
	type GuildMember,
	type SlashCommandBuilder,
	type SlashCommandSubcommandBuilder,
	type User
} from 'discord.js';

const Root = LanguageKeys.Moderation;
const RootCommand = LanguageKeys.Commands.Moderation;

export abstract class ModerationCommand<Type extends TypeVariation, ValueType> extends SkyraCommand {
	/**
	 * The moderation action this command applies.
	 */
	protected readonly action: ActionByType<Type>;

	/**
	 * Whether this command executes an undo action.
	 */
	protected readonly isUndoAction: boolean;

	/**
	 * The key for the action is active language key.
	 */
	protected readonly actionStatusKey: TypedT;

	/**
	 * Whether this command supports schedules.
	 */
	protected readonly supportsSchedule: boolean;

	/**
	 * The minimum duration for this command.
	 */
	protected readonly minimumDuration: number;

	/**
	 * The maximum duration for this command.
	 */
	protected readonly maximumDuration: number;

	/**
	 * Whether a member is required or not.
	 */
	protected readonly requiredMember: boolean;

	/**
	 * Whether a duration is required or not.
	 */
	protected readonly requiredDuration: boolean;

	/**
	 * The options for the slash command, or `null` if the command is only reachable as another command's subcommand.
	 */
	protected readonly chatInput: ModerationCommand.ChatInputOptions | null;

	protected constructor(context: ModerationCommand.LoaderContext, options: ModerationCommand.Options<Type>) {
		super(context, {
			cooldownDelay: seconds(5),
			flags: ['no-author', 'authored', 'no-dm', 'dm'],
			permissionLevel: PermissionLevels.Moderator,
			requiredMember: false,
			runIn: [CommandOptionsRunTypeEnum.GuildAny],
			...options
		});

		this.action = getAction(options.type);
		this.isUndoAction = options.isUndoAction ?? false;
		this.actionStatusKey = options.actionStatusKey ?? (this.isUndoAction ? Root.ActionIsNotActive : Root.ActionIsActive);
		this.supportsSchedule = this.action.isUndoActionAvailable && !this.isUndoAction;
		this.minimumDuration = this.action.minimumDuration;
		this.maximumDuration = this.action.maximumDuration;
		this.requiredMember = options.requiredMember ?? false;
		this.requiredDuration = this.action.durationRequired && !this.isUndoAction;
		this.chatInput = options.chatInput ?? null;
	}

	public override registerApplicationCommands(registry: ApplicationCommandRegistry) {
		const { chatInput } = this;
		if (chatInput === null) return;

		registry.registerChatInputCommand((builder) =>
			this.registerOptions(applyLocalizedBuilder(builder, chatInput.key))
				.setContexts(InteractionContextType.Guild)
				.setDefaultMemberPermissions(chatInput.defaultMemberPermissions)
		);
	}

	/**
	 * Adds the options shared by all moderation commands to a slash command or subcommand.
	 *
	 * @param builder - The builder to add the options to.
	 */
	public registerOptions<Builder extends ModerationCommand.OptionsBuilder>(builder: Builder): Builder {
		builder.addUserOption((option) => applyLocalizedBuilder(option, RootCommand.OptionsUser).setRequired(true));
		this.registerExtraOptions(builder);
		if (this.supportsSchedule) {
			builder.addStringOption((option) =>
				applyLocalizedBuilder(option, RootCommand.OptionsDuration).setMaxLength(50).setRequired(this.requiredDuration)
			);
		}

		builder
			.addStringOption((option) => applyLocalizedBuilder(option, RootCommand.OptionsReason).setMaxLength(500))
			.addBooleanOption((option) => applyLocalizedBuilder(option, RootCommand.OptionsDm))
			.addBooleanOption((option) => applyLocalizedBuilder(option, RootCommand.OptionsAnonymous))
			.addAttachmentOption((option) => applyLocalizedBuilder(option, RootCommand.OptionsEvidence));
		return builder;
	}

	public override async chatInputRun(interaction: ModerationCommand.Interaction): Promise<unknown> {
		// Everything that can fail from user input is resolved before deferring, so those errors are always ephemeral:
		const parameters = await this.resolveChatInputParameters(interaction);
		if (parameters.imageURL) await this.assertEvidenceChannel(interaction);

		const settings = await readSettings(interaction.guild);
		const show = settings.messagesModerationMessageDisplay;
		await interaction.deferReply(show ? {} : { flags: MessageFlags.Ephemeral });

		const t = show ? getSupportedLanguageT(interaction) : getSupportedUserLanguageT(interaction);
		const source = { guild: interaction.guild, member: interaction.member, author: interaction.user };
		const { targets, ...shared } = parameters;
		const [target] = targets;

		const preHandled = await this.preHandle(source, parameters);
		let log: ModerationManager.Entry;
		try {
			const context = { ...shared, t, target, preHandled };
			await this.checkTargetCanBeModerated(source, context);
			log = await this.handle(source, context);
		} catch (error) {
			// Discord explains why it refused the action, such as the target not being in a voice channel:
			if (!(error instanceof DiscordAPIError) || error.status >= 500) throw error;

			const users = `- ${getTag(target)} → ${error.message}`;
			throw t(RootCommand.ModerationFailed, { users, count: 1 });
		} finally {
			await this.postHandle(source, { ...parameters, preHandled });
		}

		const content = this.formatProcessed(t, [{ log, target }], settings.messagesModerationReasonDisplay);
		return interaction.editReply({ content });
	}

	public override messageRun(
		message: GuildMessage,
		args: ModerationCommand.Args,
		context: ModerationCommand.RunContext
	): Promise<GuildMessage | null>;

	public override async messageRun(message: GuildMessage, args: ModerationCommand.Args) {
		const resolved = { ...(await this.resolveParameters(args)), ...this.resolveMessageFlags(message, args) };
		const preHandled = await this.preHandle(message, resolved);
		const processed = [] as Array<{ log: ModerationManager.Entry; target: User }>;
		const errored = [] as Array<{ error: Error | string; target: User }>;

		const settings = await readSettings(message.guild);

		const { targets, ...handledRaw } = resolved;
		for (const target of new Set(targets)) {
			try {
				const handled = { ...handledRaw, t: args.t, target, preHandled };
				await this.checkTargetCanBeModerated(message, handled);
				const log = await this.handle(message, handled);
				processed.push({ log, target });
			} catch (error) {
				errored.push({ error: error as Error | string, target });
			}
		}

		try {
			await this.postHandle(message, { ...resolved, preHandled });
		} catch {
			// noop
		}

		// If the server was configured to automatically delete messages, delete the command and return null.
		const shouldAutoDelete = settings.messagesModerationAutoDelete;
		if (shouldAutoDelete) {
			if (message.deletable) floatPromise(deleteMessage(message));
		}

		if (settings.messagesModerationMessageDisplay) {
			const output: string[] = [];
			if (processed.length) {
				output.push(this.formatProcessed(args.t, processed, settings.messagesModerationReasonDisplay));
			}

			if (errored.length) {
				const users = errored.map(({ error, target }) => `- ${getTag(target)} → ${typeof error === 'string' ? error : error.message}`);
				output.push(args.t(LanguageKeys.Commands.Moderation.ModerationFailed, { users: users.join('\n'), count: users.length }));
			}

			// Else send the message as usual.
			const content = output.join('\n');
			const response = await send(message, content);

			// If the server was configured to automatically delete messages, untrack the editable message so it doesn't
			// get automatically deleted in the event of race-conditions. `send` + `free` is used over
			// `message.channel.send` so it can edit any existing response.
			if (shouldAutoDelete) {
				free(message);
			}

			return response;
		}

		return null;
	}

	/**
	 * Formats the cases created by the command.
	 *
	 * @param t - The translation function to use.
	 * @param processed - The cases created, alongside their targets.
	 * @param displayReason - Whether or not the reason should be included.
	 */
	protected formatProcessed(t: TFunction, processed: { log: ModerationManager.Entry; target: User }[], displayReason: boolean): string {
		const reason = displayReason ? processed[0].log.reason! : null;
		const sorted = processed.sort((a, b) => asc(a.log.id, b.log.id));
		const cases = sorted.map(({ log }) => log.id);
		const users = sorted.map(({ target }) => `\`${getTag(target)}\``);
		const range = cases.length === 1 ? cases[0] : `${cases[0]}..${cases[cases.length - 1]}`;
		const key = reason ? RootCommand.ModerationOutputWithReason : RootCommand.ModerationOutput;
		return t(key, { count: cases.length, range, users, reason });
	}

	/**
	 * Handles an action before taking the moderation action.
	 *
	 * @param source - The guild, member, and user that triggered the command.
	 * @param context - The context for the moderation command, shared for all targets.
	 * @returns The value that will be set in {@linkcode ModerationCommand.HandlerParameters.preHandled}.
	 */
	protected preHandle(source: ModerationCommand.Source, context: ModerationCommand.Parameters): Awaitable<ValueType>;
	protected preHandle() {
		return null as ValueType;
	}

	/**
	 * Handles the moderation action.
	 *
	 * @param source - The guild, member, and user that triggered the command.
	 * @param context - The context for the moderation command, for a single target.
	 */
	protected handle(
		source: ModerationCommand.Source,
		context: ModerationCommand.HandlerParameters<ValueType>
	): Promise<ModerationManager.Entry> | ModerationManager.Entry;

	protected async handle(source: ModerationCommand.Source, context: ModerationCommand.HandlerParameters<ValueType>) {
		const dataContext = this.getHandleDataContext(source, context);

		const options = this.resolveOptions(source, context);
		const data = await this.getActionData(source, context, dataContext);
		const isActive = await this.isActionActive(source, context, dataContext);

		if (this.isUndoAction) {
			// If this command is an undo action, and the action is not active, throw an error.
			if (!isActive) {
				throw context.t(this.getActionStatusKey(context));
			}

			// @ts-expect-error mismatching types due to unions
			return this.action.undo(source.guild, options, data);
		}

		// If this command is not an undo action, and the action is active, throw an error.
		if (isActive) {
			throw context.t(this.getActionStatusKey(context));
		}

		// @ts-expect-error mismatching types due to unions
		return this.action.apply(source.guild, options, data);
	}

	/**
	 * Gets the data context required for some actions, if any.
	 *
	 * @param source - The guild, member, and user that triggered the command.
	 * @param context - The context for the moderation command, for a single target.
	 */
	protected getHandleDataContext(source: ModerationCommand.Source, context: ModerationCommand.HandlerParameters<ValueType>): GetContextType<Type>;
	protected getHandleDataContext(): GetContextType<Type> {
		return null as GetContextType<Type>;
	}

	/**
	 * Checks if the action is active.
	 *
	 * @param source - The guild, member, and user that triggered the command.
	 * @param context - The context for the moderation command, for a single target.
	 * @param dataContext - The data context required for some actions, if any.
	 * @returns
	 */
	protected isActionActive(
		source: ModerationCommand.Source,
		context: ModerationCommand.HandlerParameters<ValueType>,
		dataContext: GetContextType<Type>
	): Awaitable<boolean> {
		return this.action.isActive(source.guild, context.target.id, dataContext as never);
	}

	/**
	 * Gets the key for the action status language key.
	 *
	 * @remarks
	 *
	 * Unless overridden, this method just returns the value of {@linkcode ModerationCommand.actionStatusKey}.
	 *
	 * @param context - The context for the moderation command, for a single target.
	 */
	protected getActionStatusKey(context: ModerationCommand.HandlerParameters<ValueType>): TypedT;
	protected getActionStatusKey(): TypedT {
		return this.actionStatusKey;
	}

	/**
	 * Handles an action after taking the moderation action.
	 *
	 * @param source - The guild, member, and user that triggered the command.
	 * @param context - The context for the moderation command, shared for all targets.
	 */
	protected postHandle(source: ModerationCommand.Source, context: ModerationCommand.PostHandleParameters<ValueType>): unknown;
	protected postHandle() {
		return null;
	}

	protected async checkTargetCanBeModerated(source: ModerationCommand.Source, context: ModerationCommand.HandlerParameters<ValueType>) {
		if (context.target.id === source.author.id) {
			throw context.t(Root.ActionTargetSelf);
		}

		if (context.target.id === source.guild.ownerId) {
			throw context.t(Root.ActionTargetGuildOwner);
		}

		if (isUserSelf(context.target.id)) {
			throw context.t(Root.ActionTargetSkyra);
		}

		const member = await source.guild.members.fetch(context.target.id).catch(() => {
			if (this.requiredMember) throw context.t(LanguageKeys.Misc.UserNotInGuild);
			return null;
		});

		if (member) {
			const targetHighestRolePosition = member.roles.highest.position;

			// Skyra cannot moderate members with higher role position than her:
			const me = await source.guild.members.fetchMe();
			if (targetHighestRolePosition >= me.roles.highest.position) {
				throw context.t(Root.ActionTargetHigherHierarchySkyra);
			}

			// A member who isn't a server owner is not allowed to moderate somebody with higher role than them:
			if (!isGuildOwner(source.member) && targetHighestRolePosition >= source.member.roles.highest.position) {
				throw context.t(Root.ActionTargetHigherHierarchyAuthor);
			}
		}

		return member;
	}

	protected async getActionData(
		source: ModerationCommand.Source,
		context: ModerationCommand.HandlerParameters<ValueType>,
		dataContext?: GetContextType<Type>
	): Promise<ModerationAction.Data<GetContextType<Type>>> {
		const settings = await readSettings(source.guild);
		return {
			moderator: (context.displayModerator ?? settings.messagesModeratorNameDisplay) ? source.author : null,
			sendDirectMessage:
				(context.sendDirectMessage ?? settings.messagesModerationDm) &&
				// user settings
				(await this.container.prisma.user.fetchModerationDirectMessageEnabled(context.target.id)),
			context: dataContext
		};
	}

	protected resolveOptions(
		source: ModerationCommand.Source,
		context: ModerationCommand.HandlerParameters<ValueType>
	): ModerationAction.PartialOptions<Type> {
		return {
			user: context.target,
			moderator: source.author,
			reason: context.reason,
			imageURL: context.imageURL,
			duration: context.duration
		};
	}

	/**
	 * Adds the options specific to this command, called right after the `user` option.
	 *
	 * @param builder - The builder to add the options to.
	 */
	protected registerExtraOptions(builder: ModerationCommand.OptionsBuilder): void;
	protected registerExtraOptions() {}

	/**
	 * Resolves the parameters from a slash command's options.
	 *
	 * @param interaction - The interaction that triggered the command.
	 */
	protected resolveChatInputParameters(interaction: ModerationCommand.Interaction): Awaitable<ModerationCommand.ResolvedParameters> {
		const anonymous = interaction.options.getBoolean('anonymous');
		return {
			targets: [interaction.options.getUser('user', true)],
			duration: this.resolveChatInputDuration(interaction),
			reason: interaction.options.getString('reason'),
			displayModerator: anonymous === null ? null : !anonymous,
			sendDirectMessage: interaction.options.getBoolean('dm'),
			imageURL: this.resolveChatInputEvidence(interaction)
		};
	}

	/**
	 * Resolves the overloads for the moderation command.
	 *
	 * @param args - The arguments for the moderation command.
	 * @returns A promise that resolves to a CommandContext object containing the resolved targets, duration, and reason.
	 */
	protected async resolveParameters(args: ModerationCommand.Args): Promise<ModerationCommand.Parameters> {
		return {
			targets: await this.resolveParametersUser(args),
			duration: await this.resolveParametersDuration(args),
			reason: await this.resolveParametersReason(args)
		};
	}

	/**
	 * Resolves the value for {@linkcode Parameters.targets}.
	 *
	 * @param args - The arguments for the moderation command.
	 */
	protected resolveParametersUser(args: ModerationCommand.Args): Promise<User[]> {
		return args.repeat('user', { times: 10 });
	}

	/**
	 * Resolves the value for {@linkcode Parameters.duration}.
	 *
	 * @param args - The arguments for the moderation command.
	 */
	protected async resolveParametersDuration(args: ModerationCommand.Args) {
		if (!this.requiredDuration) {
			if (args.finished) return null;
			if (!this.supportsSchedule) return null;
		}

		const result = await args.pickResult('timespan', { minimum: this.minimumDuration, maximum: this.maximumDuration });
		return result.match({
			ok: (value) => value,
			err: (error) => {
				if (!this.requiredDuration && error.identifier === LanguageKeys.Arguments.TimeSpan) return null;
				throw error;
			}
		});
	}

	/**
	 * Resolves the value for {@linkcode Parameters.reason}.
	 *
	 * @param args - The arguments for the moderation command.
	 */
	protected resolveParametersReason(args: ModerationCommand.Args): Promise<string | null> {
		return args.finished ? Promise.resolve(null) : args.rest('string');
	}

	private resolveChatInputDuration(interaction: ModerationCommand.Interaction): number | null {
		if (!this.supportsSchedule) return null;

		const parameter = interaction.options.getString('duration', this.requiredDuration);
		if (isNullishOrEmpty(parameter)) return null;

		return resolveTimeSpan(parameter, { minimum: this.minimumDuration, maximum: this.maximumDuration })
			.mapErr((key) => getSupportedUserLanguageT(interaction)(key, { parameter, minimum: this.minimumDuration, maximum: this.maximumDuration }))
			.unwrapRaw();
	}

	private resolveChatInputEvidence(interaction: ModerationCommand.Interaction): string | null {
		const attachment = interaction.options.getAttachment('evidence');
		if (attachment === null) return null;
		if (!isImageAttachment(attachment)) throw getSupportedUserLanguageT(interaction)(RootCommand.EvidenceNotImage);
		if (attachment.size > MaximumEvidenceSize) throw getSupportedUserLanguageT(interaction)(RootCommand.EvidenceTooLarge);
		return attachment.proxyURL ?? attachment.url;
	}

	/**
	 * Ensures that the evidence can be uploaded to the moderation logs, as Discord deletes the files of slash commands.
	 */
	private async assertEvidenceChannel(interaction: ModerationCommand.Interaction) {
		const channel = await getModeration(interaction.guild).fetchChannel();
		if (channel === null || !canSendEmbeds(channel) || !canSendAttachments(channel)) {
			throw getSupportedUserLanguageT(interaction)(RootCommand.EvidenceNoChannel);
		}
	}

	private resolveMessageFlags(message: GuildMessage, args: ModerationCommand.Args): ModerationCommand.SharedParameters {
		return {
			// --no-author overrides --authored, and both override the server's setting:
			displayModerator: args.getFlags('no-author') ? false : args.getFlags('authored') || null,
			// --no-dm overrides --dm, and both override the server's setting:
			sendDirectMessage: args.getFlags('no-dm') ? false : args.getFlags('dm') || null,
			imageURL: getImage(message)
		};
	}
}

export namespace ModerationCommand {
	/**
	 * The ModerationCommand Options
	 */
	export interface Options<Type extends TypeVariation> extends SkyraCommand.Options {
		type: Type;
		isUndoAction?: boolean;
		actionStatusKey?: TypedT;
		requiredMember?: boolean;
		chatInput?: ChatInputOptions;
	}

	/**
	 * The options for commands that register their own slash command.
	 */
	export interface ChatInputOptions {
		/** The base language key, suffixed with `Name` and `Description`. */
		key: string;
		defaultMemberPermissions: bigint;
	}

	export type OptionsBuilder = SlashCommandBuilder | SlashCommandSubcommandBuilder;
	export type Interaction = SkyraCommand.ChatInputInteraction;

	/**
	 * What triggered the command, satisfied by both guild messages and interactions.
	 */
	export interface Source {
		guild: Guild;
		member: GuildMember;
		author: User;
	}

	export type Args = SkyraCommand.Args;
	export type LoaderContext = SkyraCommand.LoaderContext;
	export type RunContext = SkyraCommand.RunContext;

	export interface Parameters {
		targets: User[];
		duration: number | null;
		reason: string | null;
	}

	export interface SharedParameters {
		/** Whether or not to show the moderator in the DM, `null` to use the server's setting. */
		displayModerator: boolean | null;
		/** Whether or not to DM the user, `null` to use the server's setting. */
		sendDirectMessage: boolean | null;
		imageURL: string | null;
	}

	export interface ResolvedParameters extends Parameters, SharedParameters {}

	export interface HandlerParameters<ValueType> extends Omit<ResolvedParameters, 'targets'> {
		t: TFunction;
		target: User;
		preHandled: ValueType;
	}

	export interface PostHandleParameters<ValueType> extends Parameters {
		preHandled: ValueType;
	}
}
