import { CommandMatcher, Serializer } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import type { Awaitable } from '@sapphire/utilities';

export class UserSerializer extends Serializer<string> {
	public async parse(args: Serializer.Args) {
		return this.result(args, await args.pickResult('commandMatch'));
	}

	public isValid(value: string, { t, entry, entity }: Serializer.UpdateContext): Awaitable<boolean> {
		// The saved commands may have been removed, they must not prevent others from being changed:
		const saved = (entity[entry.property] as readonly string[]).includes(value);
		// They are matched as they are saved, so names with a different case would do nothing:
		const valid = saved || (CommandMatcher.resolve(value) !== null && CommandMatcher.matchesAnyCommand(value));
		if (!valid) throw t(LanguageKeys.Serializers.InvalidCommand, { name: entry.name });
		return true;
	}

	public override stringify(value: string) {
		return (this.container.stores.get('commands').get(value) || { name: value }).name;
	}
}
