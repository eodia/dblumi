CREATE TABLE "api_personal_vars" (
	"user_id" text COLLATE "C" NOT NULL REFERENCES "users"("id") ON DELETE CASCADE,
	"collection_id" text COLLATE "C" NOT NULL REFERENCES "connections"("id") ON DELETE CASCADE,
	"environment_id" text COLLATE "C" DEFAULT '' NOT NULL,
	"name" text COLLATE "C" NOT NULL,
	"value_enc" text NOT NULL,
	"updated_at" text NOT NULL,
	PRIMARY KEY ("user_id", "collection_id", "environment_id", "name")
);

CREATE INDEX "api_personal_vars_collection_idx" ON "api_personal_vars" ("collection_id");
