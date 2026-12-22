-- When Skyra was removed from a server, as the TypeScript bot stores it. What
-- is saved about the server is deleted 30 days later.
CREATE TABLE IF NOT EXISTS "guild_removals" (
    "guild_id" VARCHAR(19) NOT NULL,
    "removed_at" TIMESTAMP(6) NOT NULL,

    CONSTRAINT "guild_removals_pkey" PRIMARY KEY ("guild_id")
);
