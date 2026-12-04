-- Permissions: system groups (admin, all), admin rights, data/column/row permissions, user attributes.
-- users.role is kept but no longer read: its meaning moves into groups and grants below.
UPDATE `groups` SET `name` = `name` || ' (2)' WHERE `name` IN ('Administrateurs', 'Tous', 'Éditeurs');
--> statement-breakpoint
ALTER TABLE `groups` ADD `kind` text DEFAULT 'custom' NOT NULL;
--> statement-breakpoint
INSERT INTO `groups` (`id`, `name`, `description`, `color`, `kind`, `created_at`, `updated_at`) VALUES
	('grp-admin', 'Administrateurs', 'Tous les droits sur dblumi.', NULL, 'admin', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
	('grp-all', 'Tous', 'Chaque utilisateur en fait partie.', NULL, 'all', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), strftime('%Y-%m-%dT%H:%M:%fZ', 'now'));
--> statement-breakpoint
CREATE TABLE `admin_rights` (
	`group_id` text NOT NULL,
	`right_name` text NOT NULL,
	PRIMARY KEY (`group_id`, `right_name`),
	FOREIGN KEY (`group_id`) REFERENCES `groups`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE TABLE `data_permissions` (
	`id` text PRIMARY KEY NOT NULL,
	`group_id` text NOT NULL,
	`connection_id` text NOT NULL,
	`database_name` text DEFAULT '' NOT NULL,
	`schema_name` text DEFAULT '' NOT NULL,
	`table_name` text DEFAULT '' NOT NULL,
	`access` text NOT NULL,
	`updated_at` text NOT NULL,
	FOREIGN KEY (`group_id`) REFERENCES `groups`(`id`) ON DELETE CASCADE,
	FOREIGN KEY (`connection_id`) REFERENCES `connections`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE UNIQUE INDEX `data_permissions_target` ON `data_permissions` (`group_id`, `connection_id`, `database_name`, `schema_name`, `table_name`);
--> statement-breakpoint
CREATE TABLE `column_permissions` (
	`id` text PRIMARY KEY NOT NULL,
	`group_id` text NOT NULL,
	`connection_id` text NOT NULL,
	`database_name` text DEFAULT '' NOT NULL,
	`schema_name` text DEFAULT '' NOT NULL,
	`table_name` text NOT NULL,
	`column_name` text NOT NULL,
	`access` text NOT NULL,
	`mask` text,
	`updated_at` text NOT NULL,
	FOREIGN KEY (`group_id`) REFERENCES `groups`(`id`) ON DELETE CASCADE,
	FOREIGN KEY (`connection_id`) REFERENCES `connections`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE UNIQUE INDEX `column_permissions_target` ON `column_permissions` (`group_id`, `connection_id`, `database_name`, `schema_name`, `table_name`, `column_name`);
--> statement-breakpoint
CREATE TABLE `row_policies` (
	`id` text PRIMARY KEY NOT NULL,
	`group_id` text NOT NULL,
	`connection_id` text NOT NULL,
	`database_name` text DEFAULT '' NOT NULL,
	`schema_name` text DEFAULT '' NOT NULL,
	`table_name` text NOT NULL,
	`match` text DEFAULT 'all' NOT NULL,
	`conditions` text DEFAULT '[]' NOT NULL,
	`description` text,
	`updated_at` text NOT NULL,
	FOREIGN KEY (`group_id`) REFERENCES `groups`(`id`) ON DELETE CASCADE,
	FOREIGN KEY (`connection_id`) REFERENCES `connections`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE UNIQUE INDEX `row_policies_target` ON `row_policies` (`group_id`, `connection_id`, `database_name`, `schema_name`, `table_name`);
--> statement-breakpoint
CREATE TABLE `user_attributes` (
	`user_id` text NOT NULL,
	`key` text NOT NULL,
	`value` text NOT NULL,
	`source` text DEFAULT 'manual' NOT NULL,
	PRIMARY KEY (`user_id`, `key`),
	FOREIGN KEY (`user_id`) REFERENCES `users`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
INSERT INTO `user_groups` (`user_id`, `group_id`) SELECT `id`, 'grp-admin' FROM `users` WHERE `role` = 'admin';
--> statement-breakpoint
INSERT INTO `admin_rights` (`group_id`, `right_name`) VALUES ('grp-all', 'create_connections');
--> statement-breakpoint
INSERT INTO `groups` (`id`, `name`, `description`, `color`, `kind`, `created_at`, `updated_at`)
	SELECT 'grp-editors', 'Éditeurs', 'Anciens éditeurs : génération de données.', NULL, 'custom', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
	WHERE EXISTS (SELECT 1 FROM `users` WHERE `role` = 'editor');
--> statement-breakpoint
INSERT INTO `admin_rights` (`group_id`, `right_name`) SELECT `id`, 'generate_data' FROM `groups` WHERE `id` = 'grp-editors';
--> statement-breakpoint
INSERT INTO `user_groups` (`user_id`, `group_id`) SELECT `id`, 'grp-editors' FROM `users` WHERE `role` = 'editor' AND EXISTS (SELECT 1 FROM `groups` WHERE `id` = 'grp-editors');
--> statement-breakpoint
INSERT INTO `data_permissions` (`id`, `group_id`, `connection_id`, `access`, `updated_at`)
	SELECT lower(hex(randomblob(16))), `group_id`, `connection_id`, 'ddl', strftime('%Y-%m-%dT%H:%M:%fZ', 'now') FROM `connection_groups`;
--> statement-breakpoint
DROP TABLE `connection_groups`;
