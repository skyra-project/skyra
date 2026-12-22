import { FT, T } from '#lib/types';

export const Name = T('commands/snipe:name');
export const Description = T('commands/snipe:description');
export const MessageEmpty = T('commands/snipe:messageEmpty');
export const EmbedTitle = T('commands/snipe:embedTitle');
export const RemovalNotice = FT<{ date: string }>('commands/snipe:removalNotice');
