CREATE TABLE "copilot_conversations" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"user_id" text COLLATE "C" NOT NULL REFERENCES "users"("id") ON DELETE CASCADE,
	"title" text NOT NULL,
	"connection_id" text COLLATE "C" REFERENCES "connections"("id") ON DELETE SET NULL,
	"database" text,
	"created_at" text COLLATE "C" NOT NULL,
	"updated_at" text COLLATE "C" NOT NULL
);
CREATE INDEX "copilot_conversations_user_idx" ON "copilot_conversations" ("user_id", "updated_at");

CREATE TABLE "copilot_messages" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"conversation_id" text COLLATE "C" NOT NULL REFERENCES "copilot_conversations"("id") ON DELETE CASCADE,
	"position" bigint NOT NULL,
	"role" text COLLATE "C" NOT NULL,
	"content" text NOT NULL,
	"attachments" text,
	"blocks" text,
	"error" text,
	"created_at" text COLLATE "C" NOT NULL
);
CREATE UNIQUE INDEX "copilot_messages_position_idx" ON "copilot_messages" ("conversation_id", "position");