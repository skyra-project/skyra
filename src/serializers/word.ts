import { readSettingsWordFilterRegExp, Serializer, type ReadonlyGuildData } from '#lib/database';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { IncomingType, OutgoingType } from '#lib/moderation/workers';
import { isValidWord } from '#utils/Security/RegexCreator';
import type { Awaitable } from '@sapphire/utilities';
import { remove as removeConfusables } from 'confusables';

export class UserSerializer extends Serializer<string> {
	public async parse(args: Serializer.Args, { t, entry, entity }: Serializer.UpdateContext) {
		const result = await args.restResult('string', { minimum: entry.minimum, maximum: entry.maximum });
		if (result.isErr()) return this.result(args, result);

		const word = removeConfusables(result.unwrap().toLowerCase());
		if (!isValidWord(word)) return this.error(t(LanguageKeys.Serializers.WordInvalid, { value: word }));
		if (await this.hasWord(entity, word)) return this.error(t(LanguageKeys.Serializers.WordIncluded, { name: entry.name, value: word }));
		return this.ok(word);
	}

	public isValid(value: string, context: Serializer.UpdateContext): Awaitable<boolean> {
		const word = removeConfusables(value.toLowerCase());
		// The website sends the whole list, which can have one from before this check:
		if (!isValidWord(word) && !context.entity.selfmodFilterRaw.includes(value)) {
			throw context.t(LanguageKeys.Serializers.WordInvalid, { value });
		}

		return value === word && this.minOrMax(value, value.length, context).isOk();
	}

	private async hasWord(settings: ReadonlyGuildData, content: string) {
		const words = settings.selfmodFilterRaw;
		if (words.includes(content)) return true;

		const regExp = readSettingsWordFilterRegExp(settings);
		if (regExp === null) return false;

		try {
			const result = await this.container.workers.send({ type: IncomingType.RunRegExp, content, regExp });
			return result.type === OutgoingType.RegExpMatch;
		} catch {
			return false;
		}
	}
}
