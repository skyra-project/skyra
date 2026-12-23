import type { LanguageHelpDisplayOptions } from '#lib/i18n/LanguageHelp';
import { FT, T } from '#lib/types';

export const MuteDescription = T('commands/moderation:muteDescription');
export const MuteExtended = T<LanguageHelpDisplayOptions>('commands/moderation:muteExtended');
export const PruneDescription = T('commands/moderation:pruneDescription');
export const PruneExtended = T<LanguageHelpDisplayOptions>('commands/moderation:pruneExtended');
export const PermissionsDescription = T('commands/moderation:permissionsDescription');
export const PermissionsExtended = T<LanguageHelpDisplayOptions>('commands/moderation:permissionsExtended');
export const RestrictAttachmentDescription = T('commands/moderation:restrictAttachmentDescription');
export const RestrictAttachmentExtended = T<LanguageHelpDisplayOptions>('commands/moderation:restrictAttachmentExtended');
export const RestrictEmbedDescription = T('commands/moderation:restrictEmbedDescription');
export const RestrictEmbedExtended = T<LanguageHelpDisplayOptions>('commands/moderation:restrictEmbedExtended');
export const RestrictEmojiDescription = T('commands/moderation:restrictEmojiDescription');
export const RestrictEmojiExtended = T<LanguageHelpDisplayOptions>('commands/moderation:restrictEmojiExtended');
export const RestrictReactionDescription = T('commands/moderation:restrictReactionDescription');
export const RestrictReactionExtended = T<LanguageHelpDisplayOptions>('commands/moderation:restrictReactionExtended');
export const RestrictVoiceDescription = T('commands/moderation:restrictVoiceDescription');
export const RestrictVoiceExtended = T<LanguageHelpDisplayOptions>('commands/moderation:restrictVoiceExtended');
export const SoftBanDescription = T('commands/moderation:softBanDescription');
export const SoftBanExtended = T<LanguageHelpDisplayOptions>('commands/moderation:softBanExtended');
export const TimeoutApplyDescription = T('commands/moderation:timeoutApplyDescription');
export const TimeoutApplyExtended = T<LanguageHelpDisplayOptions>('commands/moderation:timeoutApplyExtended');
export const TimeoutUndoDescription = T('commands/moderation:timeoutUndoDescription');
export const TimeoutUndoExtended = T<LanguageHelpDisplayOptions>('commands/moderation:timeoutUndoExtended');
export const TimeoutNotModeratable = T('commands/moderation:timeoutNotModeratable');
export const ToggleModerationDmDescription = T('commands/moderation:toggleModerationDmDescription');
export const ToggleModerationDmExtended = T<LanguageHelpDisplayOptions>('commands/moderation:toggleModerationDmExtended');
export const UnbanDescription = T('commands/moderation:unbanDescription');
export const UnbanExtended = T<LanguageHelpDisplayOptions>('commands/moderation:unbanExtended');
export const UnmuteDescription = T('commands/moderation:unmuteDescription');
export const UnmuteExtended = T<LanguageHelpDisplayOptions>('commands/moderation:unmuteExtended');
export const UnrestrictAttachmentDescription = T('commands/moderation:unrestrictAttachmentDescription');
export const UnrestrictAttachmentExtended = T<LanguageHelpDisplayOptions>('commands/moderation:unrestrictAttachmentExtended');
export const UnrestrictEmbedDescription = T('commands/moderation:unrestrictEmbedDescription');
export const UnrestrictEmbedExtended = T<LanguageHelpDisplayOptions>('commands/moderation:unrestrictEmbedExtended');
export const UnrestrictEmojiDescription = T('commands/moderation:unrestrictEmojiDescription');
export const UnrestrictEmojiExtended = T<LanguageHelpDisplayOptions>('commands/moderation:unrestrictEmojiExtended');
export const UnrestrictReactionDescription = T('commands/moderation:unrestrictReactionDescription');
export const UnrestrictReactionExtended = T<LanguageHelpDisplayOptions>('commands/moderation:unrestrictReactionExtended');
export const UnrestrictVoiceDescription = T('commands/moderation:unrestrictVoiceDescription');
export const UnrestrictVoiceExtended = T<LanguageHelpDisplayOptions>('commands/moderation:unrestrictVoiceExtended');
export const VmuteDescription = T('commands/moderation:vmuteDescription');
export const VmuteExtended = T<LanguageHelpDisplayOptions>('commands/moderation:vmuteExtended');
export const VoiceKickDescription = T('commands/moderation:voiceKickDescription');
export const VoiceKickExtended = T<LanguageHelpDisplayOptions>('commands/moderation:voiceKickExtended');
export const VunmuteDescription = T('commands/moderation:vunmuteDescription');
export const VunmuteExtended = T<LanguageHelpDisplayOptions>('commands/moderation:vunmuteExtended');
export const WarnDescription = T('commands/moderation:warnDescription');
export const WarnExtended = T<LanguageHelpDisplayOptions>('commands/moderation:warnExtended');
export const SlowmodeSet = FT<{ cooldown: number }>('commands/moderation:slowmodeSet');
export const SlowmodeReset = T('commands/moderation:slowmodeReset');
export const BanNotBannable = T('commands/moderation:banNotBannable');
export const DehoistStarting = FT<{ count: number }>('commands/moderation:dehoistStarting');
export const DehoistProgress = FT<{ count: number; percentage: number }>('commands/moderation:dehoistProgress');
export const DehoistEmbed = FT<
	{ users: number; dehoistedMemberCount: number; dehoistedWithErrorsCount: number; errored: number },
	{
		title: string;
		descriptionNoone: string;
		descriptionWithError: string;
		descriptionWithMultipleErrors: string;
		description: string;
		descriptionMultipleMembers: string;
		fieldErrorTitle: string;
	}
>('commands/moderation:dehoistEmbed');
export const KickNotKickable = T('commands/moderation:kickNotKickable');
export const LockdownLock = FT<{ channel: string }>('commands/moderation:lockdownLock');
export const LockdownLocking = FT<{ channel: string }>('commands/moderation:lockdownLocking');
export const LockdownLocked = FT<{ channel: string }>('commands/moderation:lockdownLocked');
export const LockdownUnlocked = FT<{ channel: string }>('commands/moderation:lockdownUnlocked');
export const LockdownOpen = FT<{ channel: string }>('commands/moderation:lockdownOpen');
export const MuteMuted = T('commands/moderation:muteMuted');
export const RestrictLowlevel = T('commands/moderation:restrictLowlevel');
export const PruneAlert = FT<{ count: number; total: number }>('commands/moderation:pruneAlert');
export const PruneInvalidPosition = T('commands/moderation:pruneInvalidPosition');
export const PruneNoDeletes = T('commands/moderation:pruneNoDeletes');
export const PruneLogHeader = T('commands/moderation:pruneLogHeader');
export const ToggleModerationDmToggledEnabled = T('commands/moderation:toggleModerationDmToggledEnabled');
export const ToggleModerationDmToggledDisabled = T('commands/moderation:toggleModerationDmToggledDisabled');
export const VmuteUserNotMuted = T('commands/moderation:vmuteUserNotMuted');
export const ModerationOutput = FT<{ count: number; range: string | number; users: string; reason: string | null }>(
	'commands/moderation:moderationOutput'
);
export const ModerationOutputWithReason = FT<{ count: number; range: string | number; users: string; reason: string | null }>(
	'commands/moderation:moderationOutputWithReason'
);
export const GuildBansEmpty = T('errors:guildBansEmpty');
export const GuildBansNotFound = T('errors:guildBansNotFound');
export const GuildMemberNotVoicechannel = T('errors:guildMemberNotVoicechannel');
export const ModerationFailed = FT<{ users: string; count: number }>('commands/moderation:moderationFailed');
export const ModerationDmFooter = T('commands/moderation:moderationDmFooter');
export const ModerationDmDescription = FT<{ guild: string; title: string; reason: string | null; duration: number | null }>(
	'commands/moderation:moderationDmDescription'
);
export const ModerationDmDescriptionWithReason = FT<{ guild: string; title: string; reason: string | null; duration: number | null }>(
	'commands/moderation:moderationDmDescriptionWithReason'
);
export const ModerationDmDescriptionWithDuration = FT<{ guild: string; title: string; reason: string | null; duration: number | null }>(
	'commands/moderation:moderationDmDescriptionWithDuration'
);
export const ModerationDmDescriptionWithReasonWithDuration = FT<
	{ guild: string; title: string; reason: string | null; duration: number | null },
	string
>('commands/moderation:moderationDmDescriptionWithReasonWithDuration');
export const Permissions = FT<{ username: string; id: string }>('commands/moderation:permissions');
export const PermissionsAll = T('commands/moderation:permissionsAll');
export const SlowmodeDescription = T('commands/moderation:slowmodeDescription');
export const SlowmodeExtended = T<LanguageHelpDisplayOptions>('commands/moderation:slowmodeExtended');
export const SetNicknameDescription = T('commands/moderation:setNicknameDescription');
export const SetNicknameExtended = T<LanguageHelpDisplayOptions>('commands/moderation:setNicknameExtended');
export const AddRoleDescription = T('commands/moderation:addRoleDescription');
export const AddRoleExtended = T<LanguageHelpDisplayOptions>('commands/moderation:addRoleExtended');
export const RemoveRoleDescription = T('commands/moderation:removeroleDescription');
export const RemoveRoleExtended = T<LanguageHelpDisplayOptions>('commands/moderation:removeroleExtended');
export const BanDescription = T('commands/moderation:banDescription');
export const BanExtended = T<LanguageHelpDisplayOptions>('commands/moderation:banExtended');
export const DehoistDescription = T('commands/moderation:dehoistDescription');
export const DehoistExtended = T<LanguageHelpDisplayOptions>('commands/moderation:dehoistExtended');
export const KickDescription = T('commands/moderation:kickDescription');
export const KickExtended = T<LanguageHelpDisplayOptions>('commands/moderation:kickExtended');
export const LockdownDescription = T('commands/moderation:lockdownDescription');
export const LockdownExtended = T<LanguageHelpDisplayOptions>('commands/moderation:lockdownExtended');
export const AutomaticParameterInvalidMissingAction = FT<{ name: string }>('selfModeration:commandInvalidMissingAction');
export const AutomaticParameterInvalidMissingArguments = FT<{ name: string }>('selfModeration:commandInvalidMissingArguments');
export const AutomaticParameterInvalidSoftAction = FT<{ name: string }>('selfModeration:commandInvalidSoftaction');
export const AutomaticParameterInvalidHardAction = FT<{ name: string }>('selfModeration:commandInvalidHardaction');
export const AutomaticParameterEnabled = T('selfModeration:commandEnabled');
export const AutomaticParameterDisabled = T('selfModeration:commandDisabled');
export const AutomaticParameterSoftAction = T('selfModeration:commandSoftAction');
export const AutomaticParameterSoftActionWithValue = FT<{ value: string }>('selfModeration:commandSoftActionWithValue');
export const AutomaticParameterHardAction = FT<{ value: string }>('selfModeration:commandHardAction');
export const AutomaticParameterHardActionDuration = T('selfModeration:commandHardActionDuration');
export const AutomaticParameterHardActionDurationWithValue = FT<{ value: number }>('selfModeration:commandHardActionDurationWithValue');
export const AutomaticParameterThresholdMaximum = T('selfModeration:commandThresholdMaximum');
export const AutomaticParameterThresholdMaximumWithValue = FT<{ value: number }>('selfModeration:commandThresholdMaximumWithValue');
export const AutomaticParameterThresholdDuration = T('selfModeration:commandThresholdDuration');
export const AutomaticParameterThresholdDurationWithValue = FT<{ value: number }>('selfModeration:commandThresholdDurationWithValue');
export const AutomaticParameterShow = FT<{
	kEnabled: string;
	kAlert: string;
	kLog: string;
	kDelete: string;
	kHardAction: string;
	hardActionDurationText: string;
	thresholdMaximumText: string | number;
	thresholdDurationText: string;
}>('selfModeration:commandShow');
export const AutomaticParameterShowDurationPermanent = T('selfModeration:commandShowDurationPermanent');
export const AutomaticParameterShowUnset = T('selfModeration:commandShowUnset');
export const AutomaticValueSoftActionAlert = T('selfModeration:softActionAlert');
export const AutomaticValueSoftActionLog = T('selfModeration:softActionLog');
export const AutomaticValueSoftActionDelete = T('selfModeration:softActionDelete');
export const AutomaticValueHardActionBan = T('selfModeration:hardActionBan');
export const AutomaticValueHardActionKick = T('selfModeration:hardActionKick');
export const AutomaticValueHardActionMute = T('selfModeration:hardActionMute');
export const AutomaticValueHardActionSoftBan = T('selfModeration:hardActionSoftban');
export const AutomaticValueHardActionWarning = T('selfModeration:hardActionWarning');
export const AutomaticValueHardActionNone = T('selfModeration:hardActionNone');
export const ActionApplyReason = FT<{ action: string; reason: string }>('moderationActions:applyReason');
export const ActionApplyNoReason = FT<{ action: string }>('moderationActions:applyNoReason');
export const ActionRevokeReason = FT<{ action: string; reason: string }>('moderationActions:revokeReason');
export const ActionRevokeNoReason = FT<{ action: string }>('moderationActions:revokeNoReason');
export const ActionSoftBanReason = FT<{ reason: string }>('moderationActions:softbanReason');
export const ActionUnSoftBanReason = FT<{ reason: string }>('moderationActions:unSoftbanReason');
export const ActionSoftBanNoReason = T('moderationActions:softbanNoReason');
export const ActionUnSoftBanNoReason = T('moderationActions:unSoftbanNoReason');
export const ActionSetNicknameSet = FT<{ reason: string }>('moderationActions:setNicknameSet');
export const ActionSetNicknameRemoved = FT<{ reason: string }>('moderationActions:setNicknameRemoved');
export const ActionSetNicknameNoReasonSet = T('moderationActions:setNicknameNoReasonSet');
export const ActionSetNicknameNoReasonRemoved = T('moderationActions:setNicknameNoReasonRemoved');
export const ActionSetupMuteExists = T('moderationActions:setupMuteExists');
export const ActionSetupTooManyRoles = T('moderationActions:setupTooManyRoles');
export const ActionSharedRoleSetupExisting = T('moderationActions:sharedRoleSetupExisting');
export const ActionSharedRoleSetupExistingName = T('moderationActions:sharedRoleSetupExistingName');
export const ActionSharedRoleSetupNew = T('moderationActions:sharedRoleSetupNew');
export const ActionSharedRoleSetupAsk = FT<{ role: string; channels: number; permissions: string }>('moderationActions:sharedRoleSetupAsk');
export const ActionSharedRoleSetupNoMessage = T('moderationActions:sharedRoleSetupNoMessage');
export const ActionRequiredMember = T('moderationActions:requiredMember');
export const ActionCannotManageRoles = T('moderationActions:actionCannotManageRoles');
export const ActionRoleNotConfigured = T('moderationActions:actionRoleNotConfigured');
export const ActionRoleHigherPosition = T('moderationActions:actionRoleHigherPosition');
export const ActionRoleManaged = T('moderationActions:actionRoleManaged');
export const Success = T('moderation:success');

// Slash commands, each has a `Name` and a `Description`:
export const ChatInputBan = 'commands/moderation:chatInputBan';
export const ChatInputUnban = 'commands/moderation:chatInputUnban';
export const ChatInputSoftban = 'commands/moderation:chatInputSoftban';
export const ChatInputKick = 'commands/moderation:chatInputKick';
export const ChatInputTimeout = 'commands/moderation:chatInputTimeout';
export const ChatInputUntimeout = 'commands/moderation:chatInputUntimeout';
export const ChatInputWarn = 'commands/moderation:chatInputWarn';
export const ChatInputMute = 'commands/moderation:chatInputMute';
export const ChatInputUnmute = 'commands/moderation:chatInputUnmute';
export const ChatInputNickname = 'commands/moderation:chatInputNickname';
export const ChatInputVoice = 'commands/moderation:chatInputVoice';
export const ChatInputVoiceMute = 'commands/moderation:chatInputVoiceMute';
export const ChatInputVoiceUnmute = 'commands/moderation:chatInputVoiceUnmute';
export const ChatInputVoiceKick = 'commands/moderation:chatInputVoiceKick';
export const ChatInputRole = 'commands/moderation:chatInputRole';
export const ChatInputRoleAdd = 'commands/moderation:chatInputRoleAdd';
export const ChatInputRoleRemove = 'commands/moderation:chatInputRoleRemove';
export const ChatInputRestrict = 'commands/moderation:chatInputRestrict';
export const ChatInputUnrestrict = 'commands/moderation:chatInputUnrestrict';
export const ChatInputSetup = 'commands/moderation:chatInputSetup';
export const ChatInputSetupRestrictionRole = 'commands/moderation:chatInputSetupRestrictionRole';
export const OptionsUser = 'commands/moderation:optionsUser';
export const OptionsDuration = 'commands/moderation:optionsDuration';
export const OptionsReason = 'commands/moderation:optionsReason';
export const OptionsDm = 'commands/moderation:optionsDm';
export const OptionsAnonymous = 'commands/moderation:optionsAnonymous';
export const OptionsEvidence = 'commands/moderation:optionsEvidence';
export const OptionsDeleteMessages = 'commands/moderation:optionsDeleteMessages';
export const OptionsNickname = 'commands/moderation:optionsNickname';
export const OptionsRole = 'commands/moderation:optionsRole';
export const OptionsRestrictionType = 'commands/moderation:optionsRestrictionType';
export const OptionsRestrictionRole = 'commands/moderation:optionsRestrictionRole';
export const ChatInputRestrictAttachment = 'commands/moderation:chatInputRestrictAttachment';
export const ChatInputUnrestrictAttachment = 'commands/moderation:chatInputUnrestrictAttachment';
export const ChatInputRestrictEmbed = 'commands/moderation:chatInputRestrictEmbed';
export const ChatInputUnrestrictEmbed = 'commands/moderation:chatInputUnrestrictEmbed';
export const ChatInputRestrictEmoji = 'commands/moderation:chatInputRestrictEmoji';
export const ChatInputUnrestrictEmoji = 'commands/moderation:chatInputUnrestrictEmoji';
export const ChatInputRestrictReaction = 'commands/moderation:chatInputRestrictReaction';
export const ChatInputUnrestrictReaction = 'commands/moderation:chatInputUnrestrictReaction';
export const ChatInputRestrictVoice = 'commands/moderation:chatInputRestrictVoice';
export const ChatInputUnrestrictVoice = 'commands/moderation:chatInputUnrestrictVoice';

export const EvidenceNotImage = T('commands/moderation:evidenceNotImage');
export const EvidenceTooLarge = T('commands/moderation:evidenceTooLarge');
export const MuteUseTimeout = FT<{ command: string }>('commands/moderation:muteUseTimeout');
export const RestrictionRoleNotConfigured = T('commands/moderation:restrictionRoleNotConfigured');
export const RoleHigherHierarchyAuthor = T('commands/moderation:roleHigherHierarchyAuthor');
export const RoleHigherHierarchySkyra = T('commands/moderation:roleHigherHierarchySkyra');
export const RoleNotAssignable = T('commands/moderation:roleNotAssignable');
export const SetupRestrictionRoleChannels = FT<{ previous: string; role: string; channels: readonly string[] }>(
	'commands/moderation:setupRestrictionRoleChannels'
);
export const SetupRestrictionRoleFailed = FT<{ count: number; role: string }>('commands/moderation:setupRestrictionRoleFailed');
export const SetupRestrictionRoleInUse = FT<{ role: string }>('commands/moderation:setupRestrictionRoleInUse');
export const SetupRestrictionRoleShared = T('commands/moderation:setupRestrictionRoleShared');
export const SetupRestrictionRoleSuccess = FT<{ role: string }>('commands/moderation:setupRestrictionRoleSuccess');

export const ChatInputSlowmode = 'commands/moderation:chatInputSlowmode';
export const OptionsSlowmodeDuration = 'commands/moderation:optionsSlowmodeDuration';
export const OptionsSlowmodeChannel = 'commands/moderation:optionsSlowmodeChannel';
export const ChatInputDehoist = 'commands/moderation:chatInputDehoist';
export const ChatInputModerationDm = 'commands/moderation:chatInputModerationDm';
export const OptionsModerationDmEnabled = 'commands/moderation:optionsModerationDmEnabled';
export const SlowmodeAuditLog = FT<{ user: string }>('commands/moderation:slowmodeAuditLog');
export const SlowmodeChannelReset = FT<{ channel: string }>('commands/moderation:slowmodeChannelReset');
export const SlowmodeChannelSet = FT<{ channel: string; cooldown: number }>('commands/moderation:slowmodeChannelSet');
export const SlowmodeInvalidChannel = T('commands/moderation:slowmodeInvalidChannel');
export const SlowmodeNotManageable = FT<{ channel: string }>('commands/moderation:slowmodeNotManageable');
export const SlowmodeMissingPermissions = FT<{ channel: string }>('commands/moderation:slowmodeMissingPermissions');
