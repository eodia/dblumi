-- A table's own colour and pictogram in the explorer, shared by everyone who sees the connection
CREATE TABLE `table_looks` (
	`connection_id` text NOT NULL,
	`database` text DEFAULT '' NOT NULL,
	`table_name` text NOT NULL,
	`color` text,
	`icon` text,
	`updated_at` text NOT NULL,
	PRIMARY KEY (`connection_id`, `database`, `table_name`),
	FOREIGN KEY (`connection_id`) REFERENCES `connections`(`id`) ON DELETE CASCADE
);