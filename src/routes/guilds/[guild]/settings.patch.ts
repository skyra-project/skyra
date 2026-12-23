import { authenticated, canManage, ratelimit } from '#lib/api/utils';
import {
	getConfigurableKeys,
	isSchemaKey,
	serializeSettings,
	writeSettingsTransaction,
	type GuildDataValue,
	type PermissionsNode,
	type ReadonlyGuildData,
	type SchemaDataKey,
	type Serializer
} from '#lib/database';
import { getT } from '#lib/i18n';
import { LanguageKeys } from '#lib/i18n/languageKeys';
import { resolveOnErrorCodes, seconds } from '#utils/common';
import { cast } from '#utils/util';
import { HttpCodes, Route, type MimeType } from '@sapphire/plugin-api';
import { RESTJSONErrorCodes, type Guild, type GuildMember } from 'discord.js';
import { isDeepStrictEqual } from 'node:util';

export class UserRoute extends Route {
	@authenticated()
	@ratelimit(seconds(1), 2, true)
	public async run(request: Route.Request, response: Route.Response) {
		const requestBody = (await request.readBodyJson()) as { guild_id: string; data: [SchemaDataKey, GuildDataValue][] | undefined };

		if (!requestBody.guild_id || !Array.isArray(requestBody.data) || requestBody.guild_id !== request.params.guild) {
			return response.status(HttpCodes.BadRequest).json(['Invalid body.']);
		}

		const guild = this.container.client.guilds.cache.get(requestBody.guild_id);
		if (!guild) return response.status(HttpCodes.BadRequest).json(['Guild not found.']);

		const member = await guild.members.fetch(request.auth!.id).catch(() => null);
		if (!member) return response.status(HttpCodes.BadRequest).json(['Member not found.']);

		if (!(await canManage(guild, member))) return response.error(HttpCodes.Forbidden);

		const entries = requestBody.data;
		try {
			using trx = await writeSettingsTransaction(guild);
			const data = await this.validateAll(trx.settings, guild, member, entries);
			await trx.write(Object.fromEntries(data)).submit();

			return this.sendSettings(response, trx.settings);
		} catch (errors) {
			return response.status(HttpCodes.BadRequest).json(errors);
		}
	}

	private sendSettings(response: Route.Response, settings: ReadonlyGuildData) {
		return response
			.status(HttpCodes.OK)
			.setContentType('application/json' satisfies MimeType)
			.end(serializeSettings(settings));
	}

	private async validate(key: SchemaDataKey, value: unknown, context: PartialSerializerUpdateContext) {
		const entry = getConfigurableKeys().get(key);
		if (!entry || !isSchemaKey(entry)) throw `${key}: The key ${key} does not exist in the current schema.`;
		try {
			// If null is passed, reset to default:
			if (value === null) {
				if (isPermissionsKey(entry.property)) await this.assertHierarchy(entry.property, [], context);
				return [entry.property, entry.default];
			}

			const ctx = { ...context, entry } as Serializer.UpdateContext;
			const result = await (entry.array ? this.validateArray(value, ctx) : entry.serializer.isValid(value as any, ctx));
			if (!result) throw 'The value is not valid.';
			if (isPermissionsKey(entry.property)) await this.assertHierarchy(entry.property, value as readonly PermissionsNode[], context);

			return [entry.property, value] as const;
		} catch (error) {
			if (error instanceof Error) throw `${key}: ${error.message}`;
			throw `${key}: ${error}`;
		}
	}

	private async validateArray(value: any, ctx: Serializer.UpdateContext) {
		if (!Array.isArray(value)) throw new Error('Expected an array.');

		const { serializer } = ctx.entry;
		return Promise.all(value.map((value) => serializer.isValid(value, ctx)));
	}

	/**
	 * Like the `permissionnodes` command, only the roles and members below the member's highest role can be changed.
	 */
	private async assertHierarchy(
		key: PermissionsKey,
		nodes: readonly PermissionsNode[],
		{ entity, guild, member, t }: PartialSerializerUpdateContext
	) {
		if (member.id === guild.ownerId) return;

		const previous = entity[key];
		for (const id of new Set([...previous, ...nodes].map((node) => node.id))) {
			const isChanged = !isDeepStrictEqual(
				previous.filter((node) => node.id === id).map(({ allow, deny }) => ({ allow, deny })),
				nodes.filter((node) => node.id === id).map(({ allow, deny }) => ({ allow, deny }))
			);
			// New nodes for the owner are never valid, and removing an old one changes nothing for them:
			if (!isChanged || id === guild.ownerId) continue;

			const highest =
				key === 'permissionsRoles'
					? guild.roles.cache.get(id)
					: (await resolveOnErrorCodes(guild.members.fetch(id), RESTJSONErrorCodes.UnknownMember))?.roles.highest;
			if (id === member.id || (highest && highest.position >= member.roles.highest.position)) {
				throw t(LanguageKeys.Commands.Management.PermissionNodesHigher);
			}
		}
	}

	private async validateAll(entity: ReadonlyGuildData, guild: Guild, member: GuildMember, pairs: readonly [SchemaDataKey, GuildDataValue][]) {
		const context: PartialSerializerUpdateContext = {
			entity,
			guild,
			member,
			t: getT(entity.language)
		};

		const errors: string[] = [];
		const promises = pairs.map((pair) => {
			if (!Array.isArray(pair) || pair.length !== 2) {
				errors.push('Invalid input error.');
				return null;
			}

			return this.validate(pair[0], pair[1], context).catch((error) => errors.push(error));
		});

		const results = await Promise.all(promises);
		if (errors.length === 0) return cast<readonly [SchemaDataKey, GuildDataValue][]>(results);

		throw errors;
	}
}

type PermissionsKey = 'permissionsRoles' | 'permissionsUsers';

function isPermissionsKey(key: string): key is PermissionsKey {
	return key === 'permissionsRoles' || key === 'permissionsUsers';
}

type PartialSerializerUpdateContext = Omit<Serializer.UpdateContext, 'entry'> & { member: GuildMember };
