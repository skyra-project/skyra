-- The message about a case in the moderation log, to edit it with the case.
ALTER TABLE "moderation"
    ADD COLUMN "log_channel_id" VARCHAR(19),
    ADD COLUMN "log_message_id" VARCHAR(19);
