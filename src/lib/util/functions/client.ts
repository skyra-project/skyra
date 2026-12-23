import { container } from '@sapphire/framework';

const MainClientId = '266624760782258186';

/**
 * Whether this is the main bot in production, the only one that deletes the data of the guilds it left.
 *
 * This does not make it safe to share a database: the main bot deletes the data of every guild it is not in, including
 * the ones that only the other bot is in.
 *
 * @remarks
 *
 * This checks the user Skyra is logged in as, because `CLIENT_ID` defaults to the main bot's ID.
 */
export function isMainClient() {
	const { client } = container;
	return !client.dev && client.user?.id === MainClientId;
}
