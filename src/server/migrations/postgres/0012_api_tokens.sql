CREATE TABLE "api_tokens" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"user_id" text COLLATE "C" NOT NULL REFERENCES "users"("id") ON DELETE CASCADE,
	"name" text NOT NULL,
	"prefix" text COLLATE "C" NOT NULL,
	"token_hash" text COLLATE "C" NOT NULL,
	"surfaces" text DEFAULT '[]' NOT NULL,
	"created_at" text COLLATE "C" NOT NULL,
	"last_used_at" text COLLATE "C",
	"expires_at" text COLLATE "C",
	"revoked_at" text COLLATE "C"
);

CREATE UNIQUE INDEX "api_tokens_token_hash_unique" ON "api_tokens" ("token_hash");
CREATE INDEX "api_tokens_user_idx" ON "api_tokens" ("user_id", "created_at");
