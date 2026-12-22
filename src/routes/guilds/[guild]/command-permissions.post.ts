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

		const token = await this.fetchToken(body.code);
		if (token === null) return response.error(HttpCodes.Forbidden);

		try {
			if (!(await this.isValidToken(token, member.id))) return response.error(HttpCodes.Forbidden);
			return response.json(await applyCommandPermissions(guild, token, body.changes));
		} finally {
			await this.revokeToken(token);
		}
	}

	/**
	 * Gets a token that can edit command permissions. It is only used for this request: it isn't stored nor sent back, and
	 * it must be revoked afterwards.
	 */
	private async fetchToken(code: string): Promise<string | null> {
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
			return token;
		} catch (error) {
			this.container.logger.error(error);
			return null;
		}
	}

	/**
	 * Checks who the token is from and what it can do, as the user may have picked a different account in Discord's page, or
	 * a link for a different scope.
	 */
	private async isValidToken(token: string, userId: string): Promise<boolean> {
		try {
			const { user, scopes } = await fetch<RESTGetAPIOAuth2CurrentAuthorizationResult>(
				`${RouteBases.api}${Routes.oauth2CurrentAuthorization()}`,
				{ headers: { Authorization: `Bearer ${token}` } },
				FetchResultTypes.JSON
			);
			return user?.id === userId && scopes.includes(OAuth2Scopes.ApplicationCommandsPermissionsUpdate);
		} catch (error) {
			this.container.logger.error(error);
			return false;
		}
	}

	/**
	 * Revokes the token, which would otherwise work for another week. Discord may also revoke the one the user is signed in to
	 * the dashboard with, in which case they have to sign in again.
	 */
	private async revokeToken(token: string): Promise<void> {
		const auth = this.container.server.auth!;
		try {
			await fetch(
				OAuth2Routes.tokenRevocationURL,
				{
					method: 'POST',
					body: stringify({ client_id: auth.id, client_secret: auth.secret, token, token_type_hint: 'access_token' }),
					headers: { 'Content-Type': 'application/x-www-form-urlencoded' satisfies MimeType }
				},
				FetchResultTypes.Text
			);
		} catch (error) {
			// The changes are already made at this point, so this must not make the request fail:
			this.container.logger.error('[COMMAND-PERMISSIONS] Failed to revoke a token:', error);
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
				typeof change.version === 'string' &&
				typeof change.permission === 'boolean'
		);
	}
}
