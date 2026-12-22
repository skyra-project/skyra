import { container } from '@sapphire/framework';

const MainClientId = '266624760782258186';

/**
 * Whether this is the main bot in production. Other bots are in other guilds, so if they used the same database, they
 * would see almost all of its guilds as removed.
 *
 * @remarks
 *
 * This checks the user Skyra is logged in as, because `CLIENT_ID` defaults to the main bot's ID.
 */
export function isMainClient() {
	const { client } = container;
	return !client.dev && client.user?.id === MainClientId;
}
