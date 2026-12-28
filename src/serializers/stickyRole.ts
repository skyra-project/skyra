import { Serializer, type StickyRole, type StickyRoleReplacement } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { SnowflakeRegex } from '@sapphire/discord.js-utilities';
import { isObject, type Awaitable } from '@sapphire/utilities';

export class UserSerializer extends Serializer<StickyRole> {
	public parse(_: Serializer.Args, { t }: Serializer.UpdateContext) {
		return this.error(t(LanguageKeys.Serializers.Unsupported));
	}

	public isValid(value: StickyRole, { t, guild }: Serializer.UpdateContext): Awaitable<boolean> {
		if (
			isObject(value) &&
			Object.keys(value).every((key) => key === 'user' || key === 'roles' || key === 'replaced') &&
			typeof value.user === 'string' &&
			Array.isArray(value.roles) &&
			value.roles.every((role) => typeof role === 'string' && guild.roles.cache.has(role)) &&
			(value.replaced === undefined || (Array.isArray(value.replaced) && value.replaced.every(isReplacement)))
		)
			return true;

		throw t(LanguageKeys.Serializers.StickyRoleInvalid);
	}

	public override stringify(value: StickyRole, { t, guild }: Serializer.UpdateContext) {
		const username = guild.client.users.cache.get(value.user)?.username ?? t(LanguageKeys.Serializers.UnknownUser);
		const roles = value.roles.map((role) => guild.roles.cache.get(role)?.name ?? t(LanguageKeys.Serializers.UnknownRole));
		return `[${username} -> ${roles}]`;
	}
}

/** The previous role may no longer exist. */
function isReplacement(value: unknown): value is StickyRoleReplacement {
	return (
		isObject(value) &&
		Object.keys(value).length === 2 &&
		['from', 'to'].every((key) => {
			const id: unknown = Reflect.get(value, key);
			return typeof id === 'string' && SnowflakeRegex.test(id);
		})
	);
}
