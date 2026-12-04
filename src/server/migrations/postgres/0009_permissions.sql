-- Permissions: system groups (admin, all), admin rights, data/column/row permissions, user attributes.
-- users.role is kept but no longer read: its meaning moves into groups and grants below.
UPDATE "groups" SET "name" = "name" || ' (2)' WHERE "name" IN ('Administrateurs', 'Tous', 'Éditeurs');

ALTER TABLE "groups" ADD COLUMN "kind" text COLLATE "C" DEFAULT 'custom' NOT NULL;

INSERT INTO "groups" ("id", "name", "description", "color", "kind", "created_at", "updated_at") VALUES
	('grp-admin', 'Administrateurs', 'Tous les droits sur dblumi.', NULL, 'admin', to_char(timezone('UTC', now()), 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"'), to_char(timezone('UTC', now()), 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"')),
	('grp-all', 'Tous', 'Chaque utilisateur en fait partie.', NULL, 'all', to_char(timezone('UTC', now()), 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"'), to_char(timezone('UTC', now()), 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"'));

CREATE TABLE "admin_rights" (
	"group_id" text COLLATE "C" NOT NULL REFERENCES "groups"("id") ON DELETE CASCADE,
	"right_name" text COLLATE "C" NOT NULL,
	PRIMARY KEY ("group_id", "right_name")
);

CREATE TABLE "data_permissions" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"group_id" text COLLATE "C" NOT NULL REFERENCES "groups"("id") ON DELETE CASCADE,
	"connection_id" text COLLATE "C" NOT NULL REFERENCES "connections"("id") ON DELETE CASCADE,
	"database_name" text COLLATE "C" DEFAULT '' NOT NULL,
	"schema_name" text COLLATE "C" DEFAULT '' NOT NULL,
	"table_name" text COLLATE "C" DEFAULT '' NOT NULL,
	"access" text COLLATE "C" NOT NULL,
	"updated_at" text COLLATE "C" NOT NULL
);
CREATE UNIQUE INDEX "data_permissions_target" ON "data_permissions" ("group_id", "connection_id", "database_name", "schema_name", "table_name");

CREATE TABLE "column_permissions" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"group_id" text COLLATE "C" NOT NULL REFERENCES "groups"("id") ON DELETE CASCADE,
	"connection_id" text COLLATE "C" NOT NULL REFERENCES "connections"("id") ON DELETE CASCADE,
	"database_name" text COLLATE "C" DEFAULT '' NOT NULL,
	"schema_name" text COLLATE "C" DEFAULT '' NOT NULL,
	"table_name" text COLLATE "C" NOT NULL,
	"column_name" text COLLATE "C" NOT NULL,
	"access" text COLLATE "C" NOT NULL,
	"mask" text COLLATE "C",
	"updated_at" text COLLATE "C" NOT NULL
);
CREATE UNIQUE INDEX "column_permissions_target" ON "column_permissions" ("group_id", "connection_id", "database_name", "schema_name", "table_name", "column_name");

CREATE TABLE "row_policies" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"group_id" text COLLATE "C" NOT NULL REFERENCES "groups"("id") ON DELETE CASCADE,
	"connection_id" text COLLATE "C" NOT NULL REFERENCES "connections"("id") ON DELETE CASCADE,
	"database_name" text COLLATE "C" DEFAULT '' NOT NULL,
	"schema_name" text COLLATE "C" DEFAULT '' NOT NULL,
	"table_name" text COLLATE "C" NOT NULL,
	"match" text COLLATE "C" DEFAULT 'all' NOT NULL,
	"conditions" text COLLATE "C" DEFAULT '[]' NOT NULL,
	"description" text COLLATE "C",
	"updated_at" text COLLATE "C" NOT NULL
);
CREATE UNIQUE INDEX "row_policies_target" ON "row_policies" ("group_id", "connection_id", "database_name", "schema_name", "table_name");

CREATE TABLE "user_attributes" (
	"user_id" text COLLATE "C" NOT NULL REFERENCES "users"("id") ON DELETE CASCADE,
	"key" text COLLATE "C" NOT NULL,
	"value" text COLLATE "C" NOT NULL,
	"source" text COLLATE "C" DEFAULT 'manual' NOT NULL,
	PRIMARY KEY ("user_id", "key")
);

INSERT INTO "user_groups" ("user_id", "group_id") SELECT "id", 'grp-admin' FROM "users" WHERE "role" = 'admin';

INSERT INTO "admin_rights" ("group_id", "right_name") VALUES ('grp-all', 'create_connections');

INSERT INTO "groups" ("id", "name", "description", "color", "kind", "created_at", "updated_at")
	SELECT 'grp-editors', 'Éditeurs', 'Anciens éditeurs : génération de données.', NULL, 'custom', to_char(timezone('UTC', now()), 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"'), to_char(timezone('UTC', now()), 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"')
	WHERE EXISTS (SELECT 1 FROM "users" WHERE "role" = 'editor');

INSERT INTO "admin_rights" ("group_id", "right_name") SELECT "id", 'generate_data' FROM "groups" WHERE "id" = 'grp-editors';
INSERT INTO "user_groups" ("user_id", "group_id") SELECT "id", 'grp-editors' FROM "users" WHERE "role" = 'editor' AND EXISTS (SELECT 1 FROM "groups" WHERE "id" = 'grp-editors');

INSERT INTO "data_permissions" ("id", "group_id", "connection_id", "access", "updated_at")
	SELECT md5("connection_id" || chr(31) || "group_id"), "group_id", "connection_id", 'ddl', to_char(timezone('UTC', now()), 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') FROM "connection_groups";

DROP TABLE "connection_groups";
