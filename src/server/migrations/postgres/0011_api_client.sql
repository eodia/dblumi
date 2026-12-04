CREATE TABLE "api_collections" (
	"connection_id" text COLLATE "C" PRIMARY KEY NOT NULL REFERENCES "connections"("id") ON DELETE CASCADE,
	"spec" text DEFAULT '{}' NOT NULL,
	"updated_at" text NOT NULL
);

CREATE TABLE "api_folders" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"connection_id" text COLLATE "C" NOT NULL REFERENCES "connections"("id") ON DELETE CASCADE,
	"parent_id" text COLLATE "C",
	"name" text NOT NULL,
	"spec" text DEFAULT '{}' NOT NULL,
	"sort_order" bigint DEFAULT 0 NOT NULL,
	"created_at" text NOT NULL,
	"updated_at" text NOT NULL
);

CREATE INDEX "api_folders_connection_idx" ON "api_folders" ("connection_id");

CREATE TABLE "api_requests" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"connection_id" text COLLATE "C" NOT NULL REFERENCES "connections"("id") ON DELETE CASCADE,
	"folder_id" text COLLATE "C" REFERENCES "api_folders"("id") ON DELETE CASCADE,
	"name" text NOT NULL,
	"method" text NOT NULL,
	"url" text NOT NULL,
	"spec" text NOT NULL,
	"sort_order" bigint DEFAULT 0 NOT NULL,
	"created_by" text COLLATE "C",
	"created_at" text NOT NULL,
	"updated_at" text NOT NULL
);

CREATE INDEX "api_requests_connection_idx" ON "api_requests" ("connection_id");

CREATE TABLE "api_environments" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"connection_id" text COLLATE "C" NOT NULL REFERENCES "connections"("id") ON DELETE CASCADE,
	"name" text NOT NULL,
	"variables" text DEFAULT '[]' NOT NULL,
	"sort_order" bigint DEFAULT 0 NOT NULL,
	"created_at" text NOT NULL,
	"updated_at" text NOT NULL
);

CREATE INDEX "api_environments_connection_idx" ON "api_environments" ("connection_id");

CREATE TABLE "api_history" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"user_id" text COLLATE "C" NOT NULL REFERENCES "users"("id") ON DELETE CASCADE,
	"connection_id" text COLLATE "C" NOT NULL REFERENCES "connections"("id") ON DELETE CASCADE,
	"request_id" text COLLATE "C",
	"name" text,
	"method" text NOT NULL,
	"url" text NOT NULL,
	"status" bigint,
	"error" text,
	"duration_ms" bigint NOT NULL,
	"size_bytes" bigint NOT NULL,
	"at" text NOT NULL
);

CREATE INDEX "api_history_user_connection_at_idx" ON "api_history" ("user_id", "connection_id", "at");