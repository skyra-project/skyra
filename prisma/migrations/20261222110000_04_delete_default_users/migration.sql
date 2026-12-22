-- Deletes the users that only have the default setting, as Skyra treats a missing user the same way.
-- This cannot be undone: take a backup first, stop the bot, and set how many users you expect to delete, as a PostgreSQL superuser:
-- ALTER DATABASE skyra SET skyra.expected_default_users = '<number>';
-- If it stops, correct the number and run `prisma migrate resolve --rolled-back 20261222110000_04_delete_default_users` before trying again.
-- Prisma then refuses to run the next files. psql does not, so do not run them yourself.
-- The deleted data stays in the files on disk until `VACUUM FULL ANALYZE` runs afterwards.
DO $$
DECLARE
	expected bigint := nullif(current_setting('skyra.expected_default_users', true), '')::bigint;
	needed bigint;
	unneeded bigint;
	deleted bigint;
	remaining bigint;
BEGIN
	LOCK TABLE public."user" IN SHARE ROW EXCLUSIVE MODE;
	SELECT count(*) FILTER (WHERE NOT moderation_dm), count(*) FILTER (WHERE moderation_dm) INTO needed, unneeded FROM public."user";
	RAISE NOTICE 'Users: % to keep, % to delete', needed, unneeded;

	-- A database without them needs no setting. The margin allows for changes since they were counted.
	IF unneeded NOT BETWEEN coalesce(expected, 0) * 0.95 AND coalesce(expected, 0) * 1.05 THEN
		RAISE EXCEPTION 'Found % default users to delete, but skyra.expected_default_users is %', unneeded, coalesce(expected::text, 'not set');
	END IF;

	DELETE FROM public."user" WHERE moderation_dm;
	GET DIAGNOSTICS deleted = ROW_COUNT;
	SELECT count(*) INTO remaining FROM public."user" WHERE NOT moderation_dm;

	IF deleted <> unneeded OR remaining <> needed THEN
		RAISE EXCEPTION 'Expected to delete % and keep %, but deleted % and kept %', unneeded, needed, deleted, remaining;
	END IF;
END $$;
