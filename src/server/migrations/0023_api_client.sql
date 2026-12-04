-- The settings of an API collection (a connection of driver http)
CREATE TABLE `api_collections` (
	`connection_id` text PRIMARY KEY NOT NULL,
	`spec` text DEFAULT '{}' NOT NULL,
	`updated_at` text NOT NULL,
	FOREIGN KEY (`connection_id`) REFERENCES `connections`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE TABLE `api_folders` (
	`id` text PRIMARY KEY NOT NULL,
	`connection_id` text NOT NULL,
	`parent_id` text,
	`name` text NOT NULL,
	`spec` text DEFAULT '{}' NOT NULL,
	`sort_order` integer DEFAULT 0 NOT NULL,
	`created_at` text NOT NULL,
	`updated_at` text NOT NULL,
	FOREIGN KEY (`connection_id`) REFERENCES `connections`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE INDEX `api_folders_connection_idx` ON `api_folders` (`connection_id`);
--> statement-breakpoint
CREATE TABLE `api_requests` (
	`id` text PRIMARY KEY NOT NULL,
	`connection_id` text NOT NULL,
	`folder_id` text,
	`name` text NOT NULL,
	`method` text NOT NULL,
	`url` text NOT NULL,
	`spec` text NOT NULL,
	`sort_order` integer DEFAULT 0 NOT NULL,
	`created_by` text,
	`created_at` text NOT NULL,
	`updated_at` text NOT NULL,
	FOREIGN KEY (`connection_id`) REFERENCES `connections`(`id`) ON DELETE CASCADE,
	FOREIGN KEY (`folder_id`) REFERENCES `api_folders`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE INDEX `api_requests_connection_idx` ON `api_requests` (`connection_id`);
--> statement-breakpoint
CREATE TABLE `api_environments` (
	`id` text PRIMARY KEY NOT NULL,
	`connection_id` text NOT NULL,
	`name` text NOT NULL,
	`variables` text DEFAULT '[]' NOT NULL,
	`sort_order` integer DEFAULT 0 NOT NULL,
	`created_at` text NOT NULL,
	`updated_at` text NOT NULL,
	FOREIGN KEY (`connection_id`) REFERENCES `connections`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE INDEX `api_environments_connection_idx` ON `api_environments` (`connection_id`);
--> statement-breakpoint
-- The requests sent by a user, newest kept
CREATE TABLE `api_history` (
	`id` text PRIMARY KEY NOT NULL,
	`user_id` text NOT NULL,
	`connection_id` text NOT NULL,
	`request_id` text,
	`name` text,
	`method` text NOT NULL,
	`url` text NOT NULL,
	`status` integer,
	`error` text,
	`duration_ms` integer NOT NULL,
	`size_bytes` integer NOT NULL,
	`at` text NOT NULL,
	FOREIGN KEY (`user_id`) REFERENCES `users`(`id`) ON DELETE CASCADE,
	FOREIGN KEY (`connection_id`) REFERENCES `connections`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE INDEX `api_history_user_connection_at_idx` ON `api_history` (`user_id`,`connection_id`,`at`);