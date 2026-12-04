-- Each person's folders, to file the connections of the explorer (nested, with a colour and a pictogram)
CREATE TABLE `connection_folders` (
	`id` text PRIMARY KEY NOT NULL,
	`user_id` text NOT NULL,
	`parent_id` text,
	`name` text NOT NULL,
	`color` text,
	`icon` text,
	`sort_order` integer DEFAULT 0 NOT NULL,
	`created_at` text NOT NULL,
	FOREIGN KEY (`user_id`) REFERENCES `users`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE INDEX `connection_folders_user_idx` ON `connection_folders` (`user_id`);
--> statement-breakpoint
-- Where each person filed a connection (their own or one shared with them)
CREATE TABLE `connection_folder_items` (
	`user_id` text NOT NULL,
	`connection_id` text NOT NULL,
	`folder_id` text NOT NULL,
	PRIMARY KEY (`user_id`, `connection_id`),
	FOREIGN KEY (`user_id`) REFERENCES `users`(`id`) ON DELETE CASCADE,
	FOREIGN KEY (`connection_id`) REFERENCES `connections`(`id`) ON DELETE CASCADE,
	FOREIGN KEY (`folder_id`) REFERENCES `connection_folders`(`id`) ON DELETE CASCADE
);
