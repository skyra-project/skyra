import { Args, Result, UserError, type MessageCommand } from '@sapphire/framework';
import { ArgumentStream, Parser, type ParserResult } from '@sapphire/lexure';
import type { TFunction } from '@sapphire/plugin-i18next';
import type { ChatInputCommandInteraction, Message } from 'discord.js';

export class SkyraArgs extends Args {
	public override t: TFunction;

	public constructor(message: Message, command: MessageCommand, parser: ArgumentStream, context: MessageCommand.RunContext, t: TFunction) {
		super(message, command, parser, context);
		this.t = t;
	}

	/**
	 * Consumes the entire parser and splits it by the delimiter, filtering out empty values.
	 * @param delimiter The delimiter to be used, defaults to `,`.
	 * @returns An array of values.
	 */
	public nextSplitResult({ delimiter = ',', times = Infinity }: SkyraArgs.NextSplitOptions = {}): Result<string[], UserError> {
		if (this.parser.finished) return this.missingArguments();

		const values: string[] = [];
		const parts = this.parser.many();
		if (parts.isNone()) return this.missingArguments();

		const tokens = parts
			.unwrap()
			.reduce((acc, token) => `${acc}${token.leading}${token.value}`, '')
			.split(delimiter);
		for (const part of tokens) {
			const trimmed = part.trim();
			if (trimmed.length === 0) continue;

			values.push(trimmed);
			if (values.length === times) break;
		}

		return values.length > 0 ? Args.ok(values) : this.missingArguments();
	}

	/**
	 * Consumes the entire parser and splits it by the delimiter, filtering out empty values.
	 * @param delimiter The delimiter to be used, defaults to `,`.
	 * @returns An array of values.
	 */
	public nextSplit(options?: SkyraArgs.NextSplitOptions) {
		return this.nextSplitResult(options).unwrapRaw();
	}

	public static from(command: MessageCommand, message: Message, parameters: string, context: MessageCommand.RunContext, t: TFunction) {
		const parser = new Parser(command.strategy);
		// eslint-disable-next-line @typescript-eslint/dot-notation
		const args = new ArgumentStream(parser.run(command['lexer'].run(parameters)));
		return new SkyraArgs(message, command, args, context, t);
	}

	/**
	 * Creates an instance that holds a slash command option as its only parameter, spaces included. This allows using
	 * arguments and serializers, which only read who sent the message and where.
	 */
	public static fromOption(command: MessageCommand, interaction: ChatInputCommandInteraction<'cached'>, parameter: string, t: TFunction) {
		const { client, guild, guildId, channel, channelId, member, user } = interaction;
		const message = { client, guild, guildId, channel, channelId, member, author: user, content: parameter } as unknown as Message;
		const ordered = [{ value: parameter, raw: parameter, separators: [], leading: '' }];
		const parser = new ArgumentStream({ ordered, flags: new Set(), options: new Map() } as unknown as ParserResult);
		return new SkyraArgs(message, command, parser, { commandName: command.name, commandPrefix: '/', prefix: '/' }, t);
	}
}

export namespace SkyraArgs {
	export interface NextSplitOptions {
		/**
		 * The delimiter to be used.
		 * @default ','
		 */
		delimiter?: string;

		/**
		 * The maximum amount of entries to be read.
		 * @default Infinity
		 */
		times?: number;
	}
}

declare module '@sapphire/framework' {
	export interface Args {
		t: TFunction;
	}
}
