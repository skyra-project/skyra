-- Deletes the reminders left by a command that no longer exists. Nothing runs them.
-- This cannot be undone: take a backup first, stop the bot, and set how many reminders you expect to delete, as a PostgreSQL superuser:
-- ALTER DATABASE skyra SET skyra.expected_reminders = '<number>';
-- If it stops, correct the number and run `prisma migrate resolve --rolled-back 20261222110100_05_delete_old_reminders` before trying again.
-- Prisma then refuses to run the next files. psql does not, so do not run them yourself.
-- The deleted data stays in the files on disk until `VACUUM FULL ANALYZE` runs afterwards.
DO $$
DECLARE
	expected bigint := nullif(current_setting('skyra.expected_reminders', true), '')::bigint;
	needed bigint;
	unneeded bigint;
	deleted bigint;
	remaining bigint;
BEGIN
	LOCK TABLE public.schedule IN SHARE ROW EXCLUSIVE MODE;
	SELECT count(*) FILTER (WHERE task_id <> 'reminder'), count(*) FILTER (WHERE task_id = 'reminder') INTO needed, unneeded FROM public.schedule;
	RAISE NOTICE 'Scheduled tasks: % to keep, % reminders to delete', needed, unneeded;

	-- A database without them needs no setting. The margin allows for changes since they were counted.
	IF unneeded NOT BETWEEN coalesce(expected, 0) * 0.95 AND coalesce(expected, 0) * 1.05 THEN
		RAISE EXCEPTION 'Found % reminders to delete, but skyra.expected_reminders is %', unneeded, coalesce(expected::text, 'not set');
	END IF;

	DELETE FROM public.schedule WHERE task_id = 'reminder';
	GET DIAGNOSTICS deleted = ROW_COUNT;
	SELECT count(*) INTO remaining FROM public.schedule;

	IF deleted <> unneeded OR remaining <> needed THEN
		RAISE EXCEPTION 'Expected to delete % and keep %, but deleted % and kept %', unneeded, needed, deleted, remaining;
	END IF;
END $$;
