import { LanguageKeys } from '#lib/i18n/languageKeys';
import type { ModerationCommand } from '#lib/moderation/structures/ModerationCommand';
import { SkyraCommand } from '#lib/structures/commands/SkyraCommand';
import { T, type GuildMessage } from '#lib/types';
import { seconds } from '#utils/common';
import { assertMemberPermissions } from '#utils/moderation-utilities';
import { CommandOptionsRunTypeEnum, type ApplicationCommandRegistry, type ChatInputCommand } from '@sapphire/framework';
import { send } from '@sapphire/plugin-editable-commands';
import { applyLocalizedBuilder } from '@sapphire/plugin-i18next';
import { InteractionContextType } from 'discord.js';

/**
 * A slash command whose subcommands each run an existing {@link ModerationCommand}.
 */
export abstract class ModerationGroupCommand extends SkyraCommand {
	readonly #key: string;
	readonly #defaultMemberPermissions: bigint;
	readonly #entries: ReadonlyMap<string, ModerationGroupCommand.Entry>;

	protected constructor(context: ModerationGroupCommand.LoaderContext, options: ModerationGroupCommand.Options) {
		super(context, {
			cooldownDelay: seconds(5),
			description: T(`${options.key}Description`),
			detailedDescription: LanguageKeys.Commands.Shared.SlashOnlyDetailedDescription,
			hidden: true,
			runIn: [CommandOptionsRunTypeEnum.GuildAny],
			...options
		});
		this.#key = options.key;
		this.#defaultMemberPermissions = options.defaultMemberPermissions;
		this.#entries = new Map(options.entries.map((entry) => [entry.name, entry]));
	}

	/**
	 * Gets the {@link ModerationCommand} each subcommand runs, by the subcommand's name.
	 */
	public getSubcommands(): Map<string, ModerationCommand<any, any>> {
		return new Map([...this.#entries.values()].map((entry) => [entry.name, this.#getCommand(entry)]));
	}

	public override registerApplicationCommands(registry: ApplicationCommandRegistry) {
		registry.registerChatInputCommand((builder) => {
			applyLocalizedBuilder(builder, this.#key)
				.setContexts(InteractionContextType.Guild)
				.setDefaultMemberPermissions(this.#defaultMemberPermissions);
			for (const entry of this.#entries.values()) {
				builder.addSubcommand((subcommand) => this.#getCommand(entry).registerOptions(applyLocalizedBuilder(subcommand, entry.key)));
			}

			return builder;
		});
	}

	public override messageRun(message: GuildMessage, args: SkyraCommand.Args) {
		return send(message, args.t(LanguageKeys.Commands.Shared.SlashOnlyErrorMessage));
	}

	public override async chatInputRun(interaction: SkyraCommand.ChatInputInteraction) {
		const entry = this.#entries.get(interaction.options.getSubcommand(true))!;
		const command = this.#getCommand(entry) as ModerationCommand<any, any> & ChatInputCommand;

		if (entry.requiredMemberPermissions) assertMemberPermissions(interaction, entry.requiredMemberPermissions);

		// The framework only checks this command's preconditions. Each subcommand may be disabled in the server or the
		// channel, which is a global precondition, and has its own (e.g. client permissions):
		for (const preconditions of [this.container.stores.get('preconditions'), command.preconditions]) {
			const result = await preconditions.chatInputRun(interaction, command, {});
			if (result.isErr()) throw result.unwrapErr();
		}

		return command.chatInputRun(interaction);
	}

	#getCommand(entry: ModerationGroupCommand.Entry) {
		return this.store.get(entry.command) as ModerationCommand<any, any>;
	}
}

export namespace ModerationGroupCommand {
	export type LoaderContext = SkyraCommand.LoaderContext;

	export interface Entry {
		/** The name of the subcommand, must match the value of `key` in English. */
		name: string;
		/** The base language key, suffixed with `Name` and `Description`. */
		key: string;
		/** The name of the {@link ModerationCommand} to run. */
		command: string;
		/** The permissions the member needs on top of the group's, checked in the server. */
		requiredMemberPermissions?: bigint;
	}

	export interface Options extends Partial<SkyraCommand.Options> {
		key: string;
		defaultMemberPermissions: bigint;
		entries: readonly Entry[];
	}
}
