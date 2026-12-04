---
title: Installation
---

dblumi is self-hosted. The recommended way to run it is with Docker.

## Requirements

- Docker and Docker Compose
- A PostgreSQL, MySQL, SQL Server, Oracle, SQLite, Trino, Snowflake, MongoDB, or Redis database to connect to

## Docker Compose (recommended)

Create a `docker-compose.yml` file:

```yaml
services:
  dblumi:
    image: eodia/dblumi:latest
    ports:
      - "3000:3000"
    environment:
      - JWT_SECRET=your-secret-here
    volumes:
      - dblumi-data:/data

volumes:
  dblumi-data:
```

Then run:

```bash
docker compose up -d
```

dblumi will be available at `http://localhost:3000`.

[Scheduled backups](/dblumi/features/scheduled-tasks/) are written to `backups/` in the same volume by default (`BACKUP_DIR`); mount another volume there to keep them apart.

## PostgreSQL catalog (optional)

dblumi keeps its own data in a SQLite file in the volume. To keep it in PostgreSQL instead, set `DATABASE_URL` to a PostgreSQL 16+ database of your own:

```yaml
    environment:
      - DATABASE_URL=postgres://dblumi:password@pg.example.com:5432/dblumi
```

Or start one beside dblumi with the repository's overlay, `POSTGRES_PASSWORD` set in `.env`:

```bash
docker compose -f docker-compose.yml -f docker-compose.postgres.yml up -d
```

The tables are created at startup. An existing SQLite catalog is copied over once with `dblumi-server import-sqlite`; see [environment variables](/self-hosting/environment-variables/#catalog-database).

## First launch

On first launch, you will be prompted to create an admin account. This account joins the **Administrators** group: it has every right, to manage users, groups, permissions and connections.

## Next step

[Add your first connection →](/guides/first-connection/)