const MessageRegExp = /^(?:https:\/\/(?:\w+\.)?discord(?:app)?\.com\/channels\/\d+\/(?<channelId>\d+)\/)?(?<messageId>\d{17,20})$/;

/**
 * Parses the link or the ID of a message.
 * @returns The IDs, `channelId` is `null` if only the message's ID was given. `null` if the parameter is neither.
 */
export function parseMessageReference(parameter: string): MessageReference | null {
	const groups = MessageRegExp.exec(parameter.trim())?.groups;
	return groups ? { channelId: groups.channelId ?? null, messageId: groups.messageId } : null;
}

export interface MessageReference {
	channelId: string | null;
	messageId: string;
}
