-- Aether does not read prefixes, and creates rows without one. The TypeScript bot
-- always writes its own, so this does not affect it.
ALTER TABLE "guilds" ALTER COLUMN "prefix" SET DEFAULT 's!';

-- Databases made before the baseline differ from it here.
ALTER TABLE "guilds"
    ALTER COLUMN "selfmod.links.hard-action" TYPE SMALLINT,
    ALTER COLUMN "selfmod.messages.threshold-maximum" TYPE SMALLINT,
    ALTER COLUMN "selfmod.attachments.threshold-maximum" SET DEFAULT 10;
