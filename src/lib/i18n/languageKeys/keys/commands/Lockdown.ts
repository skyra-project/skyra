import { FT, T } from '#lib/types';

// Root
export const Name = T('commands/lockdown:name');
export const Description = T('commands/lockdown:description');

// Options
export const Action = 'commands/lockdown:action';
export const Role = 'commands/lockdown:role';
export const Channel = 'commands/lockdown:channel';
export const Duration = 'commands/lockdown:duration';
export const Global = 'commands/lockdown:global';

// Action choices
export const ActionLock = T('commands/lockdown:actionLock');
export const ActionUnlock = T('commands/lockdown:actionUnlock');

// Audit logs
export const AuditLogLock = FT<{ user: string }>('commands/lockdown:auditLogLock');
export const AuditLogUnlock = FT<{ user: string }>('commands/lockdown:auditLogUnlock');
export const AuditLogExpired = T('commands/lockdown:auditLogExpired');

// Channels and threads
export const Locking = FT<{ channel: string }>('commands/lockdown:locking');
export const ChannelLocked = FT<{ channel: string; role: string }>('commands/lockdown:channelLocked');
export const ChannelLockedUntil = FT<{ channel: string; role: string; date: string }>('commands/lockdown:channelLockedUntil');
export const ChannelUnlocked = FT<{ channel: string; role: string }>('commands/lockdown:channelUnlocked');
export const ChannelAlreadyLocked = FT<{ channel: string; role: string }>('commands/lockdown:channelAlreadyLocked');
export const ChannelNotLocked = FT<{ channel: string; role: string }>('commands/lockdown:channelNotLocked');
export const ChannelUnlockConfirm = FT<{ channel: string; role: string }>('commands/lockdown:channelUnlockConfirm');
export const ChannelUnlockCancelled = FT<{ channel: string; role: string }>('commands/lockdown:channelUnlockCancelled');
export const ChannelUnlockChanged = FT<{ channel: string; role: string }>('commands/lockdown:channelUnlockChanged');
export const Cancel = T('commands/lockdown:cancel');
export const ChannelMissingPermissions = FT<{ channel: string }>('commands/lockdown:channelMissingPermissions');
export const ChannelUnmanageable = FT<{ channel: string }>('commands/lockdown:channelUnmanageable');
export const ChannelSkipped = FT<{ role: string; missing: string[] }>('commands/lockdown:channelSkipped');
export const CategoryNote = T('commands/lockdown:categoryNote');
export const CategoryFailed = FT<{ channels: string[] }>('commands/lockdown:categoryFailed');
export const CategoryOpened = FT<{ channels: string[] }>('commands/lockdown:categoryOpened');

// Server
export const GuildLocked = FT<{ role: string }>('commands/lockdown:guildLocked');
export const GuildLockedUntil = FT<{ role: string; date: string }>('commands/lockdown:guildLockedUntil');
export const GuildUnlocked = FT<{ role: string }>('commands/lockdown:guildUnlocked');
export const GuildAlreadyLocked = FT<{ role: string }>('commands/lockdown:guildAlreadyLocked');
export const GuildNotLocked = FT<{ role: string }>('commands/lockdown:guildNotLocked');
export const GuildNote = FT<{ role: string }>('commands/lockdown:guildNote');
export const GuildOtherRoles = FT<{ roles: string[] }>('commands/lockdown:guildOtherRoles');
export const GuildEveryone = FT<{ role: string }>('commands/lockdown:guildEveryone');
export const GuildUnmanageable = FT<{ role: string }>('commands/lockdown:guildUnmanageable');
export const GuildRoleTooHigh = T('commands/lockdown:guildRoleTooHigh');

// Shared errors
export const RoleAdministrator = FT<{ role: string }>('commands/lockdown:roleAdministrator');
export const MissingOwnPermissions = FT<{ missing: string[] }>('commands/lockdown:missingOwnPermissions');
export const NotFound = T('commands/lockdown:notFound');
export const Failed = T('commands/lockdown:failed');
