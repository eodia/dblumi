CREATE TABLE "connection_folders" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"user_id" text COLLATE "C" NOT NULL REFERENCES "users"("id") ON DELETE CASCADE,
	"parent_id" text COLLATE "C",
	"name" text NOT NULL,
	"color" text,
	"icon" text,
	"sort_order" bigint DEFAULT 0 NOT NULL,
	"created_at" text NOT NULL
);
CREATE INDEX "connection_folders_user_idx" ON "connection_folders" ("user_id");

CREATE TABLE "connection_folder_items" (
	"user_id" text COLLATE "C" NOT NULL REFERENCES "users"("id") ON DELETE CASCADE,
	"connection_id" text COLLATE "C" NOT NULL REFERENCES "connections"("id") ON DELETE CASCADE,
	"folder_id" text COLLATE "C" NOT NULL REFERENCES "connection_folders"("id") ON DELETE CASCADE,
	PRIMARY KEY ("user_id", "connection_id")
);
