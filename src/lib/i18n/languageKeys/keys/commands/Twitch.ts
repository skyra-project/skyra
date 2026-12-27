import type { LanguageHelpDisplayOptions } from '#lib/i18n/LanguageHelp';
import { FT, T } from '#lib/types';

export const TwitchSubscriptionDescription = T('commands/twitch:twitchSubscriptionDescription');
export const TwitchSubscriptionExtended = T<LanguageHelpDisplayOptions>('commands/twitch:twitchSubscriptionExtended');
export const TwitchSubscriptionStreamerNotFound = T('commands/twitch:twitchSubscriptionStreamerNotFound');
export const TwitchSubscriptionStatusValues = T<[string, string]>('commands/twitch:twitchSubscriptionStatusValues');
export const TwitchSubscriptionInvalidStatus = T('commands/twitch:twitchSubscriptionInvalidStatus');
export const TwitchSubscriptionAddDuplicated = T('commands/twitch:twitchSubscriptionAddDuplicated');
export const TwitchSubscriptionAddSuccessOffline = FT<{ name: string; channel: string }>('commands/twitch:twitchSubscriptionAddSuccessOffline');
export const TwitchSubscriptionAddSuccessLive = FT<{ name: string; channel: string }>('commands/twitch:twitchSubscriptionAddSuccessLive');
export const TwitchSubscriptionAddMessageForOfflineRequired = T('commands/twitch:twitchSubscriptionAddMessageForOfflineRequired');
export const TwitchSubscriptionRemoveStreamerNotSubscribed = FT<{ streamer: string }>(
	'commands/twitch:twitchSubscriptionRemoveStreamerNotSubscribed'
);
export const TwitchSubscriptionRemoveNotToProvidedChannel = FT<{ channel: string }>('commands/twitch:twitchSubscriptionRemoveNotToProvidedChannel');
export const TwitchSubscriptionRemoveStreamerStatusNotMatch = FT<{ streamer: string; status: string }>(
	'commands/twitch:twitchSubscriptionRemoveStreamerStatusNotMatch'
);
export const TwitchSubscriptionRemoveSuccessOffline = FT<{ name: string; channel: string }>('commands/twitch:twitchSubscriptionRemoveSuccessOffline');
export const TwitchSubscriptionRemoveSuccessLive = FT<{ name: string; channel: string }>('commands/twitch:twitchSubscriptionRemoveSuccessLive');
export const TwitchSubscriptionNoSubscriptions = T('commands/twitch:twitchSubscriptionNoSubscriptions');
export const TwitchSubscriptionResetSuccess = FT<{ count: number }>('commands/twitch:twitchSubscriptionResetSuccess');
export const TwitchSubscriptionShowStreamerNotSubscribed = T('commands/twitch:twitchSubscriptionShowStreamerNotSubscribed');
export const TwitchSubscriptionShowStatus = T<{ live: string; offline: string }>('commands/twitch:twitchSubscriptionShowStatus');
export const TwitchSubscriptionShowUnknownUser = T('commands/twitch:twitchSubscriptionShowUnknownUser');
export const ChatInputTwitch = 'commands/twitch:chatInputTwitch';
export const ChatInputTwitchAdd = 'commands/twitch:chatInputTwitchAdd';
export const ChatInputTwitchRemove = 'commands/twitch:chatInputTwitchRemove';
export const ChatInputTwitchReset = 'commands/twitch:chatInputTwitchReset';
export const ChatInputTwitchShow = 'commands/twitch:chatInputTwitchShow';
export const OptionsTwitchStreamer = 'commands/twitch:optionsTwitchStreamer';
export const OptionsTwitchChannel = 'commands/twitch:optionsTwitchChannel';
export const OptionsTwitchStatus = 'commands/twitch:optionsTwitchStatus';
export const OptionsTwitchMessage = 'commands/twitch:optionsTwitchMessage';
export const TwitchStatusOnline = T('commands/twitch:twitchStatusOnline');
export const TwitchStatusOffline = T('commands/twitch:twitchStatusOffline');
export const TwitchMissingChannelPermissions = FT<{ channel: string }>('commands/twitch:twitchMissingChannelPermissions');
export const TwitchMissingClientPermissions = FT<{ channel: string }>('commands/twitch:twitchMissingClientPermissions');
export const TwitchMissingMentionPermissions = FT<{ channel: string }>('commands/twitch:twitchMissingMentionPermissions');
