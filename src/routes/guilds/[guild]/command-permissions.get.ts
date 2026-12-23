import { previewCommandPermissions } from '#lib/api/command-permissions';
import { authenticated, canManage, ratelimit } from '#lib/api/utils';
import { readSettings } from '#lib/database';
import { seconds } from '#utils/common';
import { HttpCodes, Route } from '@sapphire/plugin-api';

export class UserRoute extends Route {
	@authenticated()
	@ratelimit(seconds(10), 3, true)
	public async run(request: Route.Request, response: Route.Response) {
		const guild = this.container.client.guilds.cache.get(request.params.guild);
		if (!guild) return response.error(HttpCodes.BadRequest);

		const member = await guild.members.fetch(request.auth!.id).catch(() => null);
		if (!member) return response.error(HttpCodes.BadRequest);

		if (!(await canManage(guild, member))) return response.error(HttpCodes.Forbidden);

		return response.json(await previewCommandPermissions(guild, await readSettings(guild), member));
	}
}
