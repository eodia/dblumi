-- The catalog as SQLite has it after migration 0012_connection_options,
-- column for column, so the same queries run on both: integers are bigint,
-- texts collate "C" (SQLite's byte order), dates are text
-- 'YYYY-MM-DD HH:MM:SS' in UTC, as datetime('now') writes them.

CREATE TABLE "users" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"email" text COLLATE "C" NOT NULL,
	"name" text COLLATE "C" NOT NULL,
	"password_hash" text COLLATE "C",
	"role" text COLLATE "C" DEFAULT 'viewer' NOT NULL,
	"avatar_url" text COLLATE "C",
	"oauth_provider" text COLLATE "C",
	"oauth_provider_id" text COLLATE "C",
	"anthropic_api_key" bytea,
	"created_at" text COLLATE "C" DEFAULT to_char(timezone('UTC', now()), 'YYYY-MM-DD HH24:MI:SS') NOT NULL,
	"updated_at" text COLLATE "C" DEFAULT to_char(timezone('UTC', now()), 'YYYY-MM-DD HH24:MI:SS') NOT NULL,
	"language" text COLLATE "C" DEFAULT 'fr',
	"password_changed_at" text COLLATE "C"
);

CREATE UNIQUE INDEX "users_email_unique" ON "users" ("email");

CREATE TABLE "groups" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"name" text COLLATE "C" NOT NULL,
	"description" text COLLATE "C",
	"color" text COLLATE "C",
	"created_at" text COLLATE "C" DEFAULT to_char(timezone('UTC', now()), 'YYYY-MM-DD HH24:MI:SS') NOT NULL,
	"updated_at" text COLLATE "C" DEFAULT to_char(timezone('UTC', now()), 'YYYY-MM-DD HH24:MI:SS') NOT NULL
);

CREATE TABLE "user_groups" (
	"user_id" text COLLATE "C" NOT NULL REFERENCES "users"("id") ON DELETE CASCADE,
	"group_id" text COLLATE "C" NOT NULL REFERENCES "groups"("id") ON DELETE CASCADE,
	PRIMARY KEY ("user_id", "group_id")
);

CREATE TABLE "connections" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"name" text COLLATE "C" NOT NULL,
	"driver" text COLLATE "C" NOT NULL,
	"host" text COLLATE "C",
	"port" bigint,
	"database" text COLLATE "C",
	"username" text COLLATE "C",
	"password_encrypted" bytea,
	"ssl" bigint DEFAULT 0 NOT NULL,
	"color" text COLLATE "C",
	"created_by" text COLLATE "C" NOT NULL REFERENCES "users"("id") ON DELETE CASCADE,
	"created_at" text COLLATE "C" DEFAULT to_char(timezone('UTC', now()), 'YYYY-MM-DD HH24:MI:SS') NOT NULL,
	"updated_at" text COLLATE "C" DEFAULT to_char(timezone('UTC', now()), 'YYYY-MM-DD HH24:MI:SS') NOT NULL,
	"environment" text COLLATE "C",
	"visibility" text COLLATE "C" DEFAULT 'private',
	"file_path" text COLLATE "C",
	"options" text COLLATE "C"
);

CREATE TABLE "connection_groups" (
	"connection_id" text COLLATE "C" NOT NULL REFERENCES "connections"("id") ON DELETE CASCADE,
	"group_id" text COLLATE "C" NOT NULL REFERENCES "groups"("id") ON DELETE CASCADE,
	PRIMARY KEY ("connection_id", "group_id")
);

CREATE TABLE "connection_users" (
	"connection_id" text COLLATE "C" NOT NULL REFERENCES "connections"("id") ON DELETE CASCADE,
	"user_id" text COLLATE "C" NOT NULL REFERENCES "users"("id") ON DELETE CASCADE,
	PRIMARY KEY ("connection_id", "user_id")
);

CREATE TABLE "saved_queries" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"name" text COLLATE "C" NOT NULL,
	"sql" text COLLATE "C" NOT NULL,
	"description" text COLLATE "C",
	"connection_id" text COLLATE "C" REFERENCES "connections"("id") ON DELETE SET NULL,
	"created_by" text COLLATE "C" NOT NULL REFERENCES "users"("id") ON DELETE CASCADE,
	"created_at" text COLLATE "C" DEFAULT to_char(timezone('UTC', now()), 'YYYY-MM-DD HH24:MI:SS') NOT NULL,
	"updated_at" text COLLATE "C" DEFAULT to_char(timezone('UTC', now()), 'YYYY-MM-DD HH24:MI:SS') NOT NULL,
	"folder" text COLLATE "C",
	"sort_order" bigint
);

CREATE TABLE "query_groups" (
	"query_id" text COLLATE "C" NOT NULL REFERENCES "saved_queries"("id") ON DELETE CASCADE,
	"group_id" text COLLATE "C" NOT NULL REFERENCES "groups"("id") ON DELETE CASCADE,
	"collaborative" bigint DEFAULT 0 NOT NULL,
	PRIMARY KEY ("query_id", "group_id")
);

CREATE TABLE "query_users" (
	"query_id" text COLLATE "C" NOT NULL REFERENCES "saved_queries"("id") ON DELETE CASCADE,
	"user_id" text COLLATE "C" NOT NULL REFERENCES "users"("id") ON DELETE CASCADE,
	"collaborative" bigint DEFAULT 0 NOT NULL,
	PRIMARY KEY ("query_id", "user_id")
);

CREATE TABLE "saved_query_versions" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"query_id" text COLLATE "C" NOT NULL REFERENCES "saved_queries"("id") ON DELETE CASCADE,
	"sql" text COLLATE "C" NOT NULL,
	"label" text COLLATE "C",
	"edited_by" text COLLATE "C" NOT NULL REFERENCES "users"("id"),
	"created_at" text COLLATE "C" DEFAULT to_char(timezone('UTC', now()), 'YYYY-MM-DD HH24:MI:SS') NOT NULL
);

CREATE INDEX "idx_sqv_query_created" ON "saved_query_versions" ("query_id", "created_at" DESC);

CREATE TABLE "collab_messages" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"query_id" text COLLATE "C" NOT NULL REFERENCES "saved_queries"("id") ON DELETE CASCADE,
	"user_id" text COLLATE "C" NOT NULL REFERENCES "users"("id"),
	"content" text COLLATE "C" NOT NULL,
	"created_at" text COLLATE "C" DEFAULT to_char(timezone('UTC', now()), 'YYYY-MM-DD HH24:MI:SS') NOT NULL
);

CREATE INDEX "idx_collab_msg_query_created" ON "collab_messages" ("query_id", "created_at");

CREATE TABLE "password_reset_tokens" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"user_id" text COLLATE "C" NOT NULL REFERENCES "users"("id") ON DELETE CASCADE,
	"token_hash" text COLLATE "C" NOT NULL,
	"expires_at" text COLLATE "C" NOT NULL,
	"used_at" text COLLATE "C",
	"created_at" text COLLATE "C" DEFAULT to_char(timezone('UTC', now()), 'YYYY-MM-DD HH24:MI:SS') NOT NULL
);

CREATE TABLE "revoked_tokens" (
	"jti" text COLLATE "C" PRIMARY KEY NOT NULL,
	"expires_at" text COLLATE "C" NOT NULL
);
