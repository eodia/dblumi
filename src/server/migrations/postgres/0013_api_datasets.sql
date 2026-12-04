CREATE TABLE "api_datasets" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"connection_id" text COLLATE "C" NOT NULL REFERENCES "connections"("id") ON DELETE CASCADE,
	"name" text NOT NULL,
	"columns" text DEFAULT '[]' NOT NULL,
	"rows" text DEFAULT '[]' NOT NULL,
	"created_by" text COLLATE "C",
	"created_at" text NOT NULL,
	"updated_at" text NOT NULL
);

CREATE INDEX "api_datasets_connection_idx" ON "api_datasets" ("connection_id");
