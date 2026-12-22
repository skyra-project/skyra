-- Drops the giveaways table, left by a feature that no longer exists. Databases created with Prisma do not have it.
-- This cannot be undone: take a backup first, stop the bot, and set how many giveaways you expect to delete:
-- ALTER DATABASE skyra SET skyra.expected_giveaways = '<number>';
-- To keep a copy, export it first. `set -C` keeps a second run from emptying the file:
-- set -C; psql "$DATABASE_URL" -c 'COPY public.giveaway TO STDOUT CSV HEADER' > giveaways.csv
DO $$
DECLARE
	expected bigint := nullif(current_setting('skyra.expected_giveaways', true), '')::bigint;
	unneeded bigint;
BEGIN
	IF to_regclass('public.giveaway') IS NULL THEN
		RAISE NOTICE 'There is no giveaways table';
		RETURN;
	END IF;

	LOCK TABLE public.giveaway IN ACCESS EXCLUSIVE MODE;
	SELECT count(*) INTO unneeded FROM public.giveaway;
	RAISE NOTICE 'Giveaways: % to delete', unneeded;

	-- A database without them needs no setting. The margin allows for changes since they were counted.
	IF unneeded NOT BETWEEN coalesce(expected, 0) * 0.95 AND coalesce(expected, 0) * 1.05 THEN
		RAISE EXCEPTION 'Found % giveaways to delete, but skyra.expected_giveaways is %', unneeded, coalesce(expected::text, 'not set');
	END IF;

	-- Fails instead of deleting anything else if something depends on the table:
	DROP TABLE public.giveaway RESTRICT;
END $$;
