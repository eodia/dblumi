-- Datasets of an API collection: one run iteration per row, each column a variable
CREATE TABLE `api_datasets` (
	`id` text PRIMARY KEY NOT NULL,
	`connection_id` text NOT NULL,
	`name` text NOT NULL,
	`columns` text DEFAULT '[]' NOT NULL,
	`rows` text DEFAULT '[]' NOT NULL,
	`created_by` text,
	`created_at` text NOT NULL,
	`updated_at` text NOT NULL,
	FOREIGN KEY (`connection_id`) REFERENCES `connections`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE INDEX `api_datasets_connection_idx` ON `api_datasets` (`connection_id`);
