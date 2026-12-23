-- What Skyra does with the names of new members.
ALTER TABLE "guilds"
    ADD COLUMN "names.clean" BOOLEAN NOT NULL DEFAULT false,
    ADD COLUMN "names.dehoist" BOOLEAN NOT NULL DEFAULT false;
