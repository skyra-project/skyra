import { applyCommandPermissions, getRegisteredCommands, type CommandPermissionChange } from '#lib/api/command-permissions';
import { authenticated, canManage, ratelimit } from '#lib/api/utils';
import { minutes } from '#utils/common';
import { FetchResultTypes, fetch } from '@sapphire/fetch';
import { HttpCodes, Route, type MimeType } from '@sapphire/plugin-api';
import { isObject } from '@sapphire/utilities';
import {
	ApplicationCommandPermissionType,
	OAuth2Routes,
	OAuth2Scopes,
	RouteBases,
	Routes,
	type RESTGetAPIOAuth2CurrentAuthorizationResult,
	type RESTPostOAuth2AccessTokenResult
} from 'discord.js';
import { stringify } from 'node:querystring';

export class UserRoute extends Route {
	@authenticated()
	@ratelimit(minutes(1), 3, true)
	public async run(request: Route.Request, response: Route.Response) {
		const guild = this.container.client.guilds.cache.get(request.params.guild);
		if (!guild) return response.error(HttpCodes.BadRequest);

		const body = (await request.readBodyJson()) as { code: unknown; changes: unknown };
		if (!isObject(body) || typeof body.code !== 'string' || !this.areChanges(guild.id, body.changes)) return response.badRequest();

		const member = await guild.members.fetch(request.auth!.id).catch(() => null);
		if (!member) return response.error(HttpCodes.BadRequest);

		if (!(await canManage(guild, member))) return response.error(HttpCodes.Forbidden);

		const token = await this.fetchToken(body.code, member.id);
		if (token === null) return response.error(HttpCodes.Forbidden);

		return response.json(await applyCommandPermissions(guild, token, body.changes));
	}

	/**
	 * Gets a token that can edit command permissions. It is only used for this request: it isn't stored nor sent back, and
	 * it isn't revoked either, because Discord would also revoke the one the user is signed in to the dashboard with.
	 */
	private async fetchToken(code: string, userId: string): Promise<string | null> {
		const auth = this.container.server.auth!;
		try {
			const { access_token: token } = await fetch<RESTPostOAuth2AccessTokenResult>(
				OAuth2Routes.tokenURL,
				{
					method: 'POST',
					body: stringify({
						client_id: auth.id,
						client_secret: auth.secret,
						grant_type: 'authorization_code',
						code,
						redirect_uri: auth.redirect
					}),
					headers: { 'Content-Type': 'application/x-www-form-urlencoded' satisfies MimeType }
				},
				FetchResultTypes.JSON
			);

			// The user may have picked a different account in Discord's page, or a link for a different scope:
			const { user, scopes } = await fetch<RESTGetAPIOAuth2CurrentAuthorizationResult>(
				`${RouteBases.api}${Routes.oauth2CurrentAuthorization()}`,
				{ headers: { Authorization: `Bearer ${token}` } },
				FetchResultTypes.JSON
			);
			return user?.id === userId && scopes.includes(OAuth2Scopes.ApplicationCommandsPermissionsUpdate) ? token : null;
		} catch (error) {
			this.container.logger.error(error);
			return null;
		}
	}

	private areChanges(guildId: string, value: unknown): value is CommandPermissionChange[] {
		if (!Array.isArray(value) || value.length === 0) return false;

		const commands = new Set(getRegisteredCommands(guildId).map((command) => command.id));
		return value.every(
			(change: Partial<Record<keyof CommandPermissionChange, unknown>>) =>
				isObject(change) &&
				commands.has(change.command as string) &&
				typeof change.id === 'string' &&
				/^\d{17,20}$/.test(change.id) &&
				(change.type === ApplicationCommandPermissionType.Role || change.type === ApplicationCommandPermissionType.User) &&
				(change.current === null || typeof change.current === 'boolean') &&
				typeof change.permission === 'boolean'
		);
	}
}
