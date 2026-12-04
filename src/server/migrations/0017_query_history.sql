-- Each person's executed statements (editor, batches), newest first. A deleted
-- connection keeps its history (connection_id set to NULL, connection_name kept).
CREATE TABLE `query_history` (
	`id` text PRIMARY KEY NOT NULL,
	`user_id` text NOT NULL,
	`connection_id` text,
	`connection_name` text,
	`database` text,
	`sql` text NOT NULL,
	`status` text NOT NULL,
	`error` text,
	`duration_ms` integer DEFAULT 0 NOT NULL,
	`row_count` integer,
	`source` text DEFAULT 'editor' NOT NULL,
	`executed_at` text NOT NULL,
	FOREIGN KEY (`user_id`) REFERENCES `users`(`id`) ON DELETE CASCADE,
	FOREIGN KEY (`connection_id`) REFERENCES `connections`(`id`) ON DELETE SET NULL
);
--> statement-breakpoint
CREATE INDEX `query_history_user_idx` ON `query_history` (`user_id`, `executed_at`);
--> statement-breakpoint
CREATE INDEX `query_history_connection_idx` ON `query_history` (`connection_id`, `executed_at`);