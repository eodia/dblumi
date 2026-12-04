CREATE TABLE "query_history" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"user_id" text COLLATE "C" NOT NULL REFERENCES "users"("id") ON DELETE CASCADE,
	"connection_id" text COLLATE "C" REFERENCES "connections"("id") ON DELETE SET NULL,
	"connection_name" text COLLATE "C",
	"database" text COLLATE "C",
	"sql" text COLLATE "C" NOT NULL,
	"status" text COLLATE "C" NOT NULL,
	"error" text COLLATE "C",
	"duration_ms" bigint DEFAULT 0 NOT NULL,
	"row_count" bigint,
	"source" text COLLATE "C" DEFAULT 'editor' NOT NULL,
	"executed_at" text COLLATE "C" NOT NULL
);
CREATE INDEX "query_history_user_idx" ON "query_history" ("user_id", "executed_at");
CREATE INDEX "query_history_connection_idx" ON "query_history" ("connection_id", "executed_at");