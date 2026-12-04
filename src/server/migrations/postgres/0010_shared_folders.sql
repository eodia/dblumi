CREATE TABLE "shared_connection_folders" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"parent_id" text COLLATE "C",
	"name" text NOT NULL,
	"color" text,
	"icon" text,
	"sort_order" bigint DEFAULT 0 NOT NULL,
	"created_at" text NOT NULL
);

CREATE TABLE "shared_connection_folder_items" (
	"connection_id" text COLLATE "C" PRIMARY KEY NOT NULL REFERENCES "connections"("id") ON DELETE CASCADE,
	"folder_id" text COLLATE "C" NOT NULL REFERENCES "shared_connection_folders"("id") ON DELETE CASCADE
);
