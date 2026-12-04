CREATE TABLE "scheduled_tasks" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"user_id" text COLLATE "C" NOT NULL REFERENCES "users"("id") ON DELETE CASCADE,
	"name" text COLLATE "C" NOT NULL,
	"kind" text COLLATE "C" DEFAULT 'backup' NOT NULL,
	"connection_id" text COLLATE "C" NOT NULL REFERENCES "connections"("id") ON DELETE CASCADE,
	"database" text COLLATE "C",
	"options" text COLLATE "C" DEFAULT '{}' NOT NULL,
	"cron" text COLLATE "C" NOT NULL,
	"timezone" text COLLATE "C" DEFAULT 'UTC' NOT NULL,
	"enabled" bigint DEFAULT 1 NOT NULL,
	"retention" bigint DEFAULT 7 NOT NULL,
	"last_run_at" text COLLATE "C",
	"last_status" text COLLATE "C",
	"next_run_at" text COLLATE "C",
	"created_at" text COLLATE "C" NOT NULL,
	"updated_at" text COLLATE "C" NOT NULL
);
CREATE INDEX "scheduled_tasks_user_idx" ON "scheduled_tasks" ("user_id");
CREATE INDEX "scheduled_tasks_due_idx" ON "scheduled_tasks" ("enabled", "next_run_at");

CREATE TABLE "task_runs" (
	"id" text COLLATE "C" PRIMARY KEY NOT NULL,
	"task_id" text COLLATE "C" NOT NULL REFERENCES "scheduled_tasks"("id") ON DELETE CASCADE,
	"started_at" text COLLATE "C" NOT NULL,
	"finished_at" text COLLATE "C",
	"status" text COLLATE "C" DEFAULT 'running' NOT NULL,
	"message" text COLLATE "C",
	"output_path" text COLLATE "C",
	"size_bytes" bigint
);
CREATE INDEX "task_runs_task_idx" ON "task_runs" ("task_id", "started_at");