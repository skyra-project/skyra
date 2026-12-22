-- Drops the giveaways table, left by a feature that no longer exists. Databases created with Prisma do not have it.
-- This cannot be undone: take a backup first. To keep a copy, run this in psql before the migration:
-- \copy public.giveaway TO 'giveaways.csv' CSV HEADER
BEGIN;
DO $$
DECLARE
	unneeded bigint;
BEGIN
	IF to_regclass('public.giveaway') IS NULL THEN
		RAISE NOTICE 'There is no giveaways table';
		RETURN;
	END IF;

	LOCK TABLE public.giveaway IN ACCESS EXCLUSIVE MODE;
	SELECT count(*) INTO unneeded FROM public.giveaway;
	RAISE NOTICE 'Giveaways: % to delete', unneeded;

	-- Fails instead of deleting anything else if something depends on the table:
	DROP TABLE public.giveaway RESTRICT;
END $$;
COMMIT;
