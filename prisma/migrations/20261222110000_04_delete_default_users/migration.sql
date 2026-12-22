-- Deletes the users that only have the default setting, as Skyra treats a missing user the same way.
-- This cannot be undone: take a backup first.
BEGIN;
LOCK TABLE public."user" IN SHARE ROW EXCLUSIVE MODE;

DO $$
DECLARE
	needed bigint;
	unneeded bigint;
	deleted bigint;
	remaining bigint;
BEGIN
	SELECT count(*) FILTER (WHERE NOT moderation_dm), count(*) FILTER (WHERE moderation_dm) INTO needed, unneeded FROM public."user";
	RAISE NOTICE 'Users: % to keep, % to delete', needed, unneeded;

	DELETE FROM public."user" WHERE moderation_dm;
	GET DIAGNOSTICS deleted = ROW_COUNT;
	SELECT count(*) INTO remaining FROM public."user" WHERE NOT moderation_dm;

	IF deleted <> unneeded OR remaining <> needed THEN
		RAISE EXCEPTION 'Expected to delete % and keep %, but deleted % and kept %', unneeded, needed, deleted, remaining;
	END IF;
END $$;
COMMIT;
