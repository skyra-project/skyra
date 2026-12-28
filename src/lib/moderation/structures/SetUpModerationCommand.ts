import { readSettings, writeSettings } from '#lib/database';
import { getT } from '#lib/i18n';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedUserLanguageT } from '#lib/i18n/translate';
import type { RoleTypeVariation } from '#lib/moderation';
import { ModerationCommand } from '#lib/moderation/structures/ModerationCommand';
import type { GuildMessage } from '#lib/types';
import { isAdmin, promptConfirmation, promptForMessage } from '#utils/functions';
import { TypeVariation } from '#utils/moderationConstants';
import type { Argument } from '@sapphire/framework';
import { free, send } from '@sapphire/plugin-editable-commands';
import { PermissionFlagsBits, type Role } from 'discord.js';

export abstract class SetUpModerationCommand<Type extends RoleTypeVariation, ValueType> extends ModerationCommand<Type, ValueType> {
	public constructor(context: ModerationCommand.LoaderContext, options: SetUpModerationCommand.Options<Type>) {
		super(context, {
			requiredClientPermissions: [PermissionFlagsBits.ManageRoles],
			requiredMember: true,
			actionStatusKey: options.isUndoAction
				? LanguageKeys.Moderation.ActionIsNotActiveRestrictionRole
				: LanguageKeys.Moderation.ActionIsActiveRestrictionRole,
			...options
		});
	}

	private get role() {
		return this.container.stores.get('arguments').get('role') as Argument<Role>;
	}

	public override async messageRun(
		message: GuildMessage,
		args: ModerationCommand.Args,
		context: ModerationCommand.RunContext
	): Promise<GuildMessage | null> {
		await this.inhibit(message, args, context);
		return super.messageRun(message, args, context);
	}

	public override async chatInputRun(interaction: ModerationCommand.Interaction): Promise<unknown> {
		const settings = await readSettings(interaction.guild);
		const roleId = settings[this.action.roleKey];
		if (!roleId || !interaction.guild.roles.cache.has(roleId)) {
			// `/setup` has no mute role, as `/mute` only points to `/timeout`:
			const { MuteRoleNotConfigured, RestrictionRoleNotConfigured } = LanguageKeys.Commands.Moderation;
			const key = this.action.type === TypeVariation.Mute ? MuteRoleNotConfigured : RestrictionRoleNotConfigured;
			throw getSupportedUserLanguageT(interaction)(key);
		}

		return super.chatInputRun(interaction);
	}

	protected async inhibit(message: GuildMessage, args: ModerationCommand.Args, context: ModerationCommand.RunContext) {
		// If the command messageRun is not this one (potentially help command) or the guild is null, return with no error.
		const settings = await readSettings(message.guild);
		const roleId = settings[this.action.roleKey];

		// Verify for role existence.
		const role = (roleId && message.guild.roles.cache.get(roleId)) ?? null;
		if (role) return undefined;

		// If there
		if (!(await isAdmin(message.member))) {
			this.error(LanguageKeys.Commands.Moderation.RestrictLowlevel);
		}

		const t = getT(settings.language);
		if (await promptConfirmation(message, t(LanguageKeys.Commands.Moderation.ActionSharedRoleSetupExisting))) {
			const role = (await this.askForRole(message, args, context)).unwrapRaw();
			await writeSettings(message.guild, { [this.action.roleKey]: role.id });
		} else if (await promptConfirmation(message, t(LanguageKeys.Commands.Moderation.ActionSharedRoleSetupNew))) {
			const skipped = await this.action.setup(message);

			const content = t(LanguageKeys.Commands.Moderation.Success);
			await send(message, skipped ? `${content}\n${skipped}` : content);
			// Otherwise the result of the action would replace it:
			if (skipped) free(message);
		} else {
			this.error(LanguageKeys.Commands.Management.CommandHandlerAborted);
		}

		return undefined;
	}

	protected async askForRole(message: GuildMessage, args: SetUpModerationCommand.Args, context: SetUpModerationCommand.RunContext) {
		const result = await promptForMessage(message, args.t(LanguageKeys.Commands.Moderation.ActionSharedRoleSetupExistingName));
		if (result === null) this.error(LanguageKeys.Commands.Moderation.ActionSharedRoleSetupNoMessage);

		const argument = this.role;
		return argument.run(result, { args, argument, command: this, commandContext: context, message });
	}
}

export namespace SetUpModerationCommand {
	export type Options<Type extends RoleTypeVariation> = ModerationCommand.Options<Type>;

	export type Interaction = ModerationCommand.Interaction;
	export type OptionsBuilder = ModerationCommand.OptionsBuilder;
	export type Args = ModerationCommand.Args;
	export type LoaderContext = ModerationCommand.LoaderContext;
	export type RunContext = ModerationCommand.RunContext;

	export type Parameters = ModerationCommand.Parameters;
	export type HandlerParameters<ValueType = null> = ModerationCommand.HandlerParameters<ValueType>;
	export type PostHandleParameters<ValueType = null> = ModerationCommand.PostHandleParameters<ValueType>;
}
