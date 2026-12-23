-- The application that the data belongs to. Another one is in other servers, so
-- it would delete almost everything as the data of servers it left.
CREATE TABLE "application" (
    "id" VARCHAR(19) NOT NULL,
    "is_only" BOOLEAN NOT NULL DEFAULT true CHECK ("is_only"),

    PRIMARY KEY ("is_only")
);
