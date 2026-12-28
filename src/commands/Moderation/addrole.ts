import { LanguageKeys } from '#lib/i18n/languageKeys';
import { ModerationCommand } from '#lib/moderation';
import { PermissionLevels } from '#lib/types';
import { registerRoleOption, resolveRoleOption } from '#utils/moderation-utilities';
import { TypeVariation } from '#utils/moderationConstants';
import { ApplyOptions } from '@sapphire/decorators';
import { PermissionFlagsBits, type Role } from 'discord.js';

type Type = TypeVariation.RoleAdd;
type ValueType = null;

@ApplyOptions<ModerationCommand.Options<Type>>({
	aliases: ['ar'],
	description: LanguageKeys.Commands.Moderation.AddRoleDescription,
	detailedDescription: LanguageKeys.Commands.Moderation.AddRoleExtended,
	permissionLevel: PermissionLevels.Administrator,
	requiredClientPermissions: [PermissionFlagsBits.ManageRoles],
	type: TypeVariation.RoleAdd,
	requiredMember: true,
	actionStatusKey: LanguageKeys.Moderation.ActionIsActiveRole
})
export class UserModerationCommand extends ModerationCommand<Type, ValueType> {
	protected override async resolveParameters(args: ModerationCommand.Args) {
		return {
			targets: await this.resolveParametersUser(args),
			role: await args.pick('roleName'),
			duration: await this.resolveParametersDuration(args),
			reason: await this.resolveParametersReason(args)
		};
	}

	protected override registerExtraOptions(builder: ModerationCommand.OptionsBuilder) {
		registerRoleOption(builder);
	}

	protected override async resolveChatInputParameters(interaction: ModerationCommand.Interaction) {
		return { ...(await super.resolveChatInputParameters(interaction)), role: await resolveRoleOption(interaction) };
	}

	protected override getHandleDataContext(_source: ModerationCommand.Source, context: HandlerParameters) {
		return context.role;
	}
}

interface HandlerParameters extends ModerationCommand.HandlerParameters<ValueType> {
	role: Role;
}
