-- Folders shared by everyone, kept by those who manage connections
CREATE TABLE `shared_connection_folders` (
	`id` text PRIMARY KEY NOT NULL,
	`parent_id` text,
	`name` text NOT NULL,
	`color` text,
	`icon` text,
	`sort_order` integer DEFAULT 0 NOT NULL,
	`created_at` text NOT NULL
);
--> statement-breakpoint
-- The shared folder of a connection, the same for everyone (a personal folder wins)
CREATE TABLE `shared_connection_folder_items` (
	`connection_id` text PRIMARY KEY NOT NULL,
	`folder_id` text NOT NULL,
	FOREIGN KEY (`connection_id`) REFERENCES `connections`(`id`) ON DELETE CASCADE,
	FOREIGN KEY (`folder_id`) REFERENCES `shared_connection_folders`(`id`) ON DELETE CASCADE
);
