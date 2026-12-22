-- Not run by Prisma. Restores the values saved by migration.sql. To apply the migration again afterwards,
-- also delete its row from "_prisma_migrations". Changes made to the state of repaired cases since then are lost.
BEGIN;
UPDATE public.moderation m SET type = b.type, metadata = b.metadata
FROM moderation_repair.backup b
WHERE m.guild_id = b.guild_id AND m.case_id = b.case_id;
DROP SCHEMA moderation_repair CASCADE;
COMMIT;
