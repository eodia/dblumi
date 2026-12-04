-- SSH tunnel of a connection: the database is reached through `ssh -L` (secrets encrypted like the password)
ALTER TABLE `connections` ADD `ssh_enabled` integer DEFAULT 0 NOT NULL;
--> statement-breakpoint
ALTER TABLE `connections` ADD `ssh_host` text;
--> statement-breakpoint
ALTER TABLE `connections` ADD `ssh_port` integer;
--> statement-breakpoint
ALTER TABLE `connections` ADD `ssh_user` text;
--> statement-breakpoint
ALTER TABLE `connections` ADD `ssh_auth` text;
--> statement-breakpoint
ALTER TABLE `connections` ADD `ssh_password_encrypted` blob;
--> statement-breakpoint
ALTER TABLE `connections` ADD `ssh_private_key_encrypted` blob;
--> statement-breakpoint
ALTER TABLE `connections` ADD `ssh_passphrase_encrypted` blob;
