-- The highest number of a deleted case in each guild, which no other one gets.
CREATE TABLE "deleted_case" (
    "guild_id" VARCHAR(19) NOT NULL PRIMARY KEY,
    "case_id" INTEGER NOT NULL
);
