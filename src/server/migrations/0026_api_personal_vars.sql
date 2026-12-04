-- A user's personal value of a collection variable (environment_id '') or of
-- an environment variable: overrides the shared value for them only, always encrypted
CREATE TABLE `api_personal_vars` (
	`user_id` text NOT NULL,
	`collection_id` text NOT NULL,
	`environment_id` text DEFAULT '' NOT NULL,
	`name` text NOT NULL,
	`value_enc` text NOT NULL,
	`updated_at` text NOT NULL,
	PRIMARY KEY(`user_id`, `collection_id`, `environment_id`, `name`),
	FOREIGN KEY (`user_id`) REFERENCES `users`(`id`) ON DELETE CASCADE,
	FOREIGN KEY (`collection_id`) REFERENCES `connections`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE INDEX `api_personal_vars_collection_idx` ON `api_personal_vars` (`collection_id`);
