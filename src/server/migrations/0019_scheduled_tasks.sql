-- Scheduled tasks (database backups, SQL scripts) run by the server's worker
CREATE TABLE `scheduled_tasks` (
	`id` text PRIMARY KEY NOT NULL,
	`user_id` text NOT NULL,
	`name` text NOT NULL,
	`kind` text DEFAULT 'backup' NOT NULL,
	`connection_id` text NOT NULL,
	`database` text,
	`options` text DEFAULT '{}' NOT NULL,
	`cron` text NOT NULL,
	`timezone` text DEFAULT 'UTC' NOT NULL,
	`enabled` integer DEFAULT 1 NOT NULL,
	`retention` integer DEFAULT 7 NOT NULL,
	`last_run_at` text,
	`last_status` text,
	`next_run_at` text,
	`created_at` text NOT NULL,
	`updated_at` text NOT NULL,
	FOREIGN KEY (`user_id`) REFERENCES `users`(`id`) ON DELETE CASCADE,
	FOREIGN KEY (`connection_id`) REFERENCES `connections`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE INDEX `scheduled_tasks_user_idx` ON `scheduled_tasks` (`user_id`);
--> statement-breakpoint
CREATE INDEX `scheduled_tasks_due_idx` ON `scheduled_tasks` (`enabled`, `next_run_at`);
--> statement-breakpoint
-- One execution of a task: its status, and the file a backup wrote
CREATE TABLE `task_runs` (
	`id` text PRIMARY KEY NOT NULL,
	`task_id` text NOT NULL,
	`started_at` text NOT NULL,
	`finished_at` text,
	`status` text DEFAULT 'running' NOT NULL,
	`message` text,
	`output_path` text,
	`size_bytes` integer,
	FOREIGN KEY (`task_id`) REFERENCES `scheduled_tasks`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE INDEX `task_runs_task_idx` ON `task_runs` (`task_id`, `started_at`);