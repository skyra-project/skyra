-- Drops the custom commands column, left by a feature that no longer exists. Databases created with Prisma do not have it.
-- This cannot be undone: take a backup first. To keep a copy, run this in psql before the migration:
-- \copy (SELECT id, "custom-commands" FROM public.guilds WHERE "custom-commands" <> '[]') TO 'custom-commands.csv' CSV HEADER
BEGIN;
DO $$
DECLARE
	guilds bigint;
	unneeded bigint;
	remaining bigint;
BEGIN
	IF NOT EXISTS (
		SELECT 1 FROM information_schema.columns WHERE table_schema = 'public' AND table_name = 'guilds' AND column_name = 'custom-commands'
	) THEN
		RAISE NOTICE 'There is no custom commands column';
		RETURN;
	END IF;

	LOCK TABLE public.guilds IN ACCESS EXCLUSIVE MODE;
	SELECT count(*), count(*) FILTER (WHERE "custom-commands" <> '[]') INTO guilds, unneeded FROM public.guilds;
	RAISE NOTICE 'Servers: % to keep, % of them with custom commands to delete', guilds, unneeded;

	ALTER TABLE public.guilds DROP COLUMN "custom-commands" RESTRICT;
	SELECT count(*) INTO remaining FROM public.guilds;

	IF remaining <> guilds THEN
		RAISE EXCEPTION 'Expected to keep % servers, but kept %', guilds, remaining;
	END IF;
END $$;
COMMIT;
