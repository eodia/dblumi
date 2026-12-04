CREATE TABLE "table_looks" (
	"connection_id" text COLLATE "C" NOT NULL REFERENCES "connections"("id") ON DELETE CASCADE,
	"database" text COLLATE "C" DEFAULT '' NOT NULL,
	"table_name" text COLLATE "C" NOT NULL,
	"color" text COLLATE "C",
	"icon" text COLLATE "C",
	"updated_at" text COLLATE "C" NOT NULL,
	PRIMARY KEY ("connection_id", "database", "table_name")
);