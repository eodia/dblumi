ALTER TABLE "connections" ADD COLUMN "ssh_enabled" bigint DEFAULT 0 NOT NULL;
ALTER TABLE "connections" ADD COLUMN "ssh_host" text COLLATE "C";
ALTER TABLE "connections" ADD COLUMN "ssh_port" bigint;
ALTER TABLE "connections" ADD COLUMN "ssh_user" text COLLATE "C";
ALTER TABLE "connections" ADD COLUMN "ssh_auth" text COLLATE "C";
ALTER TABLE "connections" ADD COLUMN "ssh_password_encrypted" bytea;
ALTER TABLE "connections" ADD COLUMN "ssh_private_key_encrypted" bytea;
ALTER TABLE "connections" ADD COLUMN "ssh_passphrase_encrypted" bytea;