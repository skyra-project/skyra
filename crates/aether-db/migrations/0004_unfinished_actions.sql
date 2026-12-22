-- What Skyra is doing to a user while it has no case yet. A row that stays was
-- interrupted, and is completed or dropped after asking Discord what happened.
-- A user has several when Discord does not let her look.
CREATE TABLE "unfinished_action" (
    "guild_id" VARCHAR(19) NOT NULL,
    "user_id" VARCHAR(19) NOT NULL,
    "created_at" TIMESTAMP(6) NOT NULL,
    "check_at" TIMESTAMP(6) NOT NULL,
    "data" JSONB NOT NULL,

    PRIMARY KEY ("guild_id", "user_id", "created_at")
);

CREATE INDEX "IDX_moderation_guild_user" ON "moderation"("guild_id", "user_id");
