-- CreateTable
CREATE TABLE "guild_removals" (
    "guild_id" VARCHAR(19) NOT NULL,
    "removed_at" TIMESTAMP(6) NOT NULL,

    CONSTRAINT "guild_removals_pkey" PRIMARY KEY ("guild_id")
);
