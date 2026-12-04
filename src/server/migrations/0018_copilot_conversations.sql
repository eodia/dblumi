-- Each person's copilot conversations, to reopen them from the panel's history
CREATE TABLE `copilot_conversations` (
	`id` text PRIMARY KEY NOT NULL,
	`user_id` text NOT NULL,
	`title` text NOT NULL,
	`connection_id` text,
	`database` text,
	`created_at` text NOT NULL,
	`updated_at` text NOT NULL,
	FOREIGN KEY (`user_id`) REFERENCES `users`(`id`) ON DELETE CASCADE,
	FOREIGN KEY (`connection_id`) REFERENCES `connections`(`id`) ON DELETE SET NULL
);
--> statement-breakpoint
CREATE INDEX `copilot_conversations_user_idx` ON `copilot_conversations` (`user_id`, `updated_at`);
--> statement-breakpoint
-- Their messages, in order: the words shown, the files' names (`attachments`, JSON), the
-- files' text for the model (`blocks`, JSON, capped; images are not kept) and a failed answer's error
CREATE TABLE `copilot_messages` (
	`id` text PRIMARY KEY NOT NULL,
	`conversation_id` text NOT NULL,
	`position` integer NOT NULL,
	`role` text NOT NULL,
	`content` text NOT NULL,
	`attachments` text,
	`blocks` text,
	`error` text,
	`created_at` text NOT NULL,
	FOREIGN KEY (`conversation_id`) REFERENCES `copilot_conversations`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE UNIQUE INDEX `copilot_messages_position_idx` ON `copilot_messages` (`conversation_id`, `position`);