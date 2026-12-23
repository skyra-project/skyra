-- Repairs moderation cases that older versions stored wrongly. Take a backup and stop the bot first:
-- it caches cases for 15 minutes and could write the old metadata back.
-- The time below, 2024-04-06 15:00, is when Skyra's own database got the types of today. Any other database, such as Skyra
-- Beta's, may have got them at another time: check it first, as every correct case from before the time below would get a
-- wrong type.
-- The original values are kept in "moderation_repair"."backup", see rollback.sql.
-- Never run this file by hand on a repaired database. The existing schema makes a second run fail, but if the schema
-- was dropped, every old type would move down again.
DO $$
BEGIN
	LOCK TABLE moderation IN SHARE ROW EXCLUSIVE MODE;

	-- A new database has nothing to repair, and one that was reset may still have the schema below.
	IF NOT EXISTS (SELECT 1 FROM moderation) THEN
		RAISE NOTICE 'There are no cases to repair';
		RETURN;
	END IF;

	-- Every row that may change, with its original values. It has its own schema so Prisma does not see it as drift.
	CREATE SCHEMA moderation_repair;
	CREATE TABLE moderation_repair.backup AS
	SELECT guild_id, case_id, user_id, created_at, type, metadata FROM moderation
	WHERE created_at IS NULL OR created_at < '2024-04-06 15:00';
	ALTER TABLE moderation_repair.backup ADD PRIMARY KEY (guild_id, case_id);

	-- Only for the lookups below, which are very slow without them. Dropped at the end.
	CREATE INDEX moderation_repair_case ON moderation (guild_id, case_id);
	CREATE INDEX moderation_repair_user ON moderation (guild_id, user_id, case_id);

	-- 1. Before v8 (2019-11-03), reverting a mute or warning set the "undo" bit on the original case.
	--    Restore only cases that are certainly originals: they saved roles or a duration, or they are the user's first case
	--    of that type, were followed by its undo case, and no case was deleted from the server before them.
	--    8 = Archived, which is what v8 stored for the same event. 2 = Temporary.
	WITH old AS (
		SELECT guild_id, case_id, metadata, duration, extra_data,
			row_number() OVER same_type AS position,
			lead(metadata) OVER same_type AS next_metadata
		FROM moderation
		WHERE type IN (2, 7) AND (created_at IS NULL OR created_at < '2019-11-03 14:00')
		WINDOW same_type AS (PARTITION BY guild_id, user_id, type ORDER BY case_id)
	)
	UPDATE moderation m
	SET metadata = (m.metadata & ~1) | 8 | (CASE WHEN m.duration > 0 THEN 2 ELSE 0 END)
	FROM old
	WHERE m.guild_id = old.guild_id AND m.case_id = old.case_id AND old.metadata = 1
		AND (old.duration IS NOT NULL OR coalesce(old.extra_data::text NOT IN ('null', '[]'), false)
			OR (old.position = 1 AND old.next_metadata = 1 AND (
				SELECT min(p.case_id) <= 1 AND count(*) = old.case_id - min(p.case_id) + 1 FROM moderation p
				WHERE p.guild_id = old.guild_id AND p.case_id <= old.case_id
			)));

	-- 2. From May 2020 to April 2024 finished timed cases were never marked as finished. 16 = Completed.
	--    Cases that still have a scheduled task are left alone, and so are mutes that saved roles and have no unmute after
	--    them: the user may still be muted, and "/unmute" only gives back the roles saved in an unfinished mute.
	UPDATE moderation m
	SET metadata = m.metadata | 16
	WHERE m.duration > 0 AND m.metadata & 25 = 0
		AND (m.created_at IS NULL OR (m.created_at < '2024-04-06 15:00'
			AND extract(epoch FROM m.created_at) * 1000 + m.duration < extract(epoch FROM now() AT TIME ZONE 'UTC') * 1000))
		AND NOT EXISTS (
			SELECT 1 FROM schedule s
			WHERE s.data->>'guildID' = m.guild_id AND s.data->>'caseID' = m.case_id::text
		)
		AND (m.type <> 2 OR coalesce(m.extra_data::text IN ('null', '[]'), true) OR EXISTS (
			SELECT 1 FROM moderation u
			WHERE u.guild_id = m.guild_id AND u.user_id = m.user_id AND u.type = 2 AND u.metadata & 1 = 1 AND u.case_id > m.case_id
		));

	-- 3. The April 2024 rewrite removed "Prune" (3) from the type list, so every later type moved down by one,
	--    but existing rows kept the old numbers. The last old-style case is from 13:14 and the first new one from 16:06.
	UPDATE moderation SET type = type - 1
	WHERE type >= 4 AND (created_at IS NULL OR created_at < '2024-04-06 15:00');

	DROP INDEX moderation_repair_case, moderation_repair_user;

	-- Keep only the rows that changed.
	DELETE FROM moderation_repair.backup b USING moderation m
	WHERE m.guild_id = b.guild_id AND m.case_id = b.case_id AND m.type = b.type AND m.metadata = b.metadata;
END $$;
