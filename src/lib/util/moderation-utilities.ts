import { LanguageKeys } from '#lib/i18n/languageKeys';
import { getSupportedUserLanguageT } from '#lib/i18n/translate';
import type { ModerationCommand } from '#lib/moderation';
import type { SkyraArgs } from '#lib/structures';
import { seconds } from '#utils/common';
import { isGuildOwner } from '#utils/functions';
import { resolveTimeSpan } from '#utils/resolvers';
import { applyLocalizedBuilder } from '@sapphire/plugin-i18next';
import { isNullishOrEmpty } from '@sapphire/utilities';
import { PermissionFlagsBits, type ChatInputCommandInteraction, type Role } from 'discord.js';

const Root = LanguageKeys.Commands.Moderation;

export const SecondsOptions = ['s', 'sec', 'secs', 'second', 'seconds'] as const;
export const MinutesOptions = ['m', 'min', 'mins', 'minute', 'minutes'] as const;
export const HoursOptions = ['h', 'hr', 'hrs', 'hour', 'hours'] as const;
export const DaysOptions = ['d', 'day', 'days'] as const;
export const TimeOptions = [...SecondsOptions, ...MinutesOptions, ...HoursOptions, ...DaysOptions] as const;

const maximum = seconds.fromDays(7);

export function getSeconds(args: SkyraArgs) {
	const result =
		getUnit(args, SecondsOptions) +
		getUnit(args, MinutesOptions, seconds.fromMinutes) +
		getUnit(args, HoursOptions, seconds.fromHours) +
		getUnit(args, DaysOptions, seconds.fromDays);
	return Math.min(result, maximum);
}

function getUnit(args: SkyraArgs, flags: readonly string[], cb?: (value: number) => number) {
	const value = args.getOption(...flags);
	if (value === null) return 0;

	const parsed = Number(value);
	return Number.isInteger(parsed) ? (cb ? cb(parsed) : parsed) : 0;
}

export function registerDeleteMessagesOption(builder: ModerationCommand.OptionsBuilder) {
	builder.addStringOption((option) => applyLocalizedBuilder(option, Root.OptionsDeleteMessages).setMaxLength(50));
}

/**
 * Resolves the `delete-messages` option.
 * @returns The amount of seconds of messages to delete, `0` if the option was not provided.
 */
export function resolveDeleteMessagesOption(interaction: ModerationCommand.Interaction): number {
	const parameter = interaction.options.getString('delete-messages');
	if (isNullishOrEmpty(parameter)) return 0;

	const range = { minimum: 0, maximum: seconds(maximum) };
	const duration = resolveTimeSpan(parameter, range)
		.mapErr((key) => getSupportedUserLanguageT(interaction)(key, { parameter, ...range }))
		.unwrapRaw();
	return Math.floor(seconds.fromMilliseconds(duration));
}

export function registerRoleOption(builder: ModerationCommand.OptionsBuilder) {
	builder.addRoleOption((option) => applyLocalizedBuilder(option, Root.OptionsRole).setRequired(true));
}

/**
 * Ensures the member who used the command has the given permissions in the server, for the actions that need more than
 * what the command itself asks for.
 */
export function assertMemberPermissions(interaction: ChatInputCommandInteraction<'cached'>, permissions: bigint) {
	const missing = interaction.member.permissions.missing(permissions);
	if (missing.length > 0) throw getSupportedUserLanguageT(interaction)(LanguageKeys.Preconditions.UserPermissions, { missing });
}

/**
 * Resolves the `role` option, ensuring both the member and Skyra are allowed to manage it.
 */
export async function resolveRoleOption(interaction: ModerationCommand.Interaction): Promise<Role> {
	const role = interaction.options.getRole('role', true);
	await assertManageableRoles(interaction, [role]);
	return role;
}

/**
 * Ensures the member is allowed to manage all the roles, whether or not Skyra is. Deleted roles are ignored.
 */
export function assertMemberManageableRoles(interaction: ChatInputCommandInteraction<'cached'>, roleIds: Iterable<string>) {
	assertMemberPermissions(interaction, PermissionFlagsBits.ManageRoles);
	if (isGuildOwner(interaction.member)) return;

	const { position } = interaction.member.roles.highest;
	for (const id of roleIds) {
		const role = interaction.guild.roles.cache.get(id);
		if (role && role.position >= position) throw getSupportedUserLanguageT(interaction)(Root.RoleHigherHierarchyAuthor);
	}
}

/**
 * Ensures both the member and Skyra are allowed to give all the roles.
 */
export async function assertManageableRoles(interaction: ChatInputCommandInteraction<'cached'>, roles: Iterable<Role>) {
	const t = getSupportedUserLanguageT(interaction);
	const me = await interaction.guild.members.fetchMe();
	for (const role of roles) {
		if (role.managed || role.id === interaction.guildId) throw t(Root.RoleNotAssignable);
		if (role.position >= me.roles.highest.position) throw t(Root.RoleHigherHierarchySkyra);
		if (!isGuildOwner(interaction.member) && role.position >= interaction.member.roles.highest.position) throw t(Root.RoleHigherHierarchyAuthor);
	}
}
