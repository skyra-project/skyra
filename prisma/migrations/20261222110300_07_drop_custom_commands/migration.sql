-- Drops the custom commands column, left by a feature that no longer exists. Databases created with Prisma do not have it.
-- This cannot be undone: take a backup first, stop the bot, and set how many servers with custom commands you expect to delete:
-- ALTER DATABASE skyra SET skyra.expected_custom_commands = '<number>';
-- The deleted data stays in the files on disk until `VACUUM FULL ANALYZE` runs afterwards.
-- To keep a copy, export it first. `set -C` keeps a second run from emptying the file:
-- set -C; psql "$DATABASE_URL" -c "COPY (SELECT id, \"custom-commands\" FROM public.guilds WHERE \"custom-commands\" <> '[]') TO STDOUT CSV HEADER" > custom-commands.csv
DO $$
DECLARE
	expected bigint := nullif(current_setting('skyra.expected_custom_commands', true), '')::bigint;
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

	-- A database without them needs no setting. The margin allows for changes since they were counted.
	IF unneeded NOT BETWEEN coalesce(expected, 0) * 0.95 AND coalesce(expected, 0) * 1.05 THEN
		RAISE EXCEPTION 'Found % servers with custom commands to delete, but skyra.expected_custom_commands is %', unneeded, coalesce(expected::text, 'not set');
	END IF;

	ALTER TABLE public.guilds DROP COLUMN "custom-commands" RESTRICT;
	SELECT count(*) INTO remaining FROM public.guilds;

	IF remaining <> guilds THEN
		RAISE EXCEPTION 'Expected to keep % servers, but kept %', guilds, remaining;
	END IF;
END $$;
