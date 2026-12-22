-- Deletes the reminders left by a command that no longer exists. Nothing runs them.
-- This cannot be undone: take a backup first.
BEGIN;
LOCK TABLE public.schedule IN SHARE ROW EXCLUSIVE MODE;

DO $$
DECLARE
	needed bigint;
	unneeded bigint;
	deleted bigint;
	remaining bigint;
BEGIN
	SELECT count(*) FILTER (WHERE task_id <> 'reminder'), count(*) FILTER (WHERE task_id = 'reminder') INTO needed, unneeded FROM public.schedule;
	RAISE NOTICE 'Scheduled tasks: % to keep, % reminders to delete', needed, unneeded;

	DELETE FROM public.schedule WHERE task_id = 'reminder';
	GET DIAGNOSTICS deleted = ROW_COUNT;
	SELECT count(*) INTO remaining FROM public.schedule;

	IF deleted <> unneeded OR remaining <> needed THEN
		RAISE EXCEPTION 'Expected to delete % and keep %, but deleted % and kept %', unneeded, needed, deleted, remaining;
	END IF;
END $$;
COMMIT;
