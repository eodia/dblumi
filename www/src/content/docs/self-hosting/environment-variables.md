---
title: Environment variables
---

## Core

| Variable | Required | Default | Description |
|----------|----------|---------|-------------|
| `JWT_SECRET` | Yes | — | Signs the session tokens: 32 characters at least (`openssl rand -base64 48`). Changing it signs everyone out |
| `DBLUMI_ENCRYPTION_KEY` | Yes | — | Encrypts the connection passwords: 64 hex characters (`openssl rand -hex 32`). Keep it: without it, the saved passwords are lost |
| `BASE_URL` | No | `http://localhost:3000` | The public address of dblumi, as users type it: links in emails and the Keycloak return address |
| `PORT` | No | `3000` | Port the server listens on |
| `LOG_LEVEL` | No | `info` | `fatal`, `error`, `warn`, `info`, `debug` or `trace` |
| `SQLITE_ALLOWED_DIR` | No | — | When set, SQLite connections only open files inside this directory. dblumi's own database is always refused |
| `DBLUMI_SSH_BIN` | No | `ssh` | The OpenSSH client used for [SSH tunnels](/dblumi/guides/first-connection/#ssh-tunnel). Set a full path when `ssh` is not on the `PATH`. The Docker image ships it |
| `NODE_ENV` | No | — | `production` (set by the Docker image) turns off the CORS allowance for the Vite dev server |
| `DBLUMI_PUBLIC_DIR` | No | `src/web/dist` | The built web client (`/app/public` in the Docker image) |
| `QUERY_HISTORY_LIMIT` | No | `5000` | Query history entries kept per user (the oldest go first). `0` turns the recording off |

The Docker image keeps its data in the `/data` volume: `DATABASE_PATH=/data/dblumi.db`.

## Catalog database

dblumi keeps its own data (users, connections, saved queries…) in a SQLite file by default. Set `DATABASE_URL` to keep it in PostgreSQL instead — a container beside dblumi, or a server of your company.

| Variable | Default | Description |
|----------|---------|-------------|
| `DATABASE_PATH` | `./data/dblumi.db` | The SQLite catalog, when `DATABASE_URL` is not set |
| `DATABASE_URL` | — (SQLite) | A PostgreSQL 16+ database of your own: `postgres://user:password@host:5432/dblumi`. With `docker-compose.postgres.yml`: the `db` container |
| `POSTGRES_USER` | `dblumi` | `docker-compose.postgres.yml` only: PostgreSQL role |
| `POSTGRES_PASSWORD` | — (required) | `docker-compose.postgres.yml` only: its password (letters and digits, or URL-encoded) |
| `POSTGRES_DB` | `dblumi` | `docker-compose.postgres.yml` only: PostgreSQL database |
| `POSTGRES_PORT` | `5432` | `docker-compose.postgres.yml` only: port published on 127.0.0.1 |

`DATABASE_URL` accepts `sslmode`: `disable`, `prefer` (default) and `require` encrypt without checking the certificate, as libpq does; `verify-ca` and `verify-full` check it against the system's certificates and `sslrootcert` (a PEM file). The tables are created at startup. To move an existing SQLite catalog to an empty PostgreSQL one: `dblumi-server import-sqlite [path]`, with `DATABASE_URL` set.

## Authentication

| Variable | Required | Description |
|----------|----------|-------------|
| `KEYCLOAK_ISSUER` | No | The realm's address: `https://keycloak.example.com/realms/<realm>` (with `/auth` before `/realms` on Keycloak 16 and older) |
| `KEYCLOAK_CLIENT_ID` | No | The client ID |
| `KEYCLOAK_CLIENT_SECRET` | No | The client secret |
| `OIDC_GROUPS_CLAIM` | No | Name of the claim holding the user's groups (e.g. `groups`). Each sign-in replaces the user's custom groups with the dblumi groups of the same names. Unset: memberships are left alone. See [Groups from the identity provider](/dblumi/self-hosting/auth-sso/#groups-from-the-identity-provider) |

Keycloak sign-in shows once the three are set. See [Auth & SSO](/dblumi/self-hosting/auth-sso/#keycloak-oidc).

## AI Copilot

| Variable | Required | Default | Description |
|----------|----------|---------|-------------|
| `AI_PROVIDER` | No | `anthropic` if `ANTHROPIC_API_KEY` is set, else `openai` if `OPENAI_API_KEY` is, else `none` | `anthropic`, `openai`, `mistral`, `openai-compatible` or `none` |
| `AI_API_KEY` | No | `ANTHROPIC_API_KEY`, else `OPENAI_API_KEY` | The provider's key. Without a key, the copilot is off |
| `AI_MODEL` | No | `claude-sonnet-5-5` (Anthropic), `mistral-large-latest` (Mistral), `gpt-4.1` (the others) | The model |
| `AI_BASE_URL` | For `openai-compatible` | The provider's address | What comes before `/chat/completions` (Azure OpenAI, a gateway, Ollama…); for `anthropic`, before `/v1/messages` |
| `AI_HOURLY_QUOTA` | No | — (unlimited) | Copilot messages per person per hour |
| `AI_PROVIDER_SSL_VERIFY` | No | `true` | Set to `false` to skip TLS certificate verification on AI provider calls (self-signed corporate proxy or internal gateway). Only affects the copilot, not database connections |
| `ANTHROPIC_API_KEY` | No | — | Fallback for `AI_API_KEY`; alone, selects `anthropic` |
| `OPENAI_API_KEY` | No | — | Fallback for `AI_API_KEY`; alone, selects `openai` |

`OLLAMA_*`, `AZURE_OPENAI_*`, `MISTRAL_API_KEY` and the `*_MODEL` variables are no longer read since v0.2.4 — see [AI Copilot › Migrating from v0.2.3](/dblumi/features/ai-copilot/#migrating-from-v023).

## Scheduled tasks

| Variable | Default | Description |
|----------|---------|-------------|
| `BACKUP_DIR` | `backups` next to `DATABASE_PATH` (`/data/backups` in the Docker image) | Where [scheduled backups](/dblumi/features/scheduled-tasks/) are written. Keep it on a volume |
| `TASKS_WORKER` | `true` | `false` keeps this process from running the scheduled tasks (the API still manages them). With several replicas, each due task runs once anyway |

## SMTP (password reset)

Required only if you want the "Forgot password?" feature. Without SMTP, users can only change their password from their profile menu (when logged in).

| Variable | Required | Default | Description |
|----------|----------|---------|-------------|
| `SMTP_HOST` | No | — | SMTP server hostname |
| `SMTP_PORT` | No | `587` | SMTP server port |
| `SMTP_USER` | No | — | SMTP username |
| `SMTP_PASS` | No | — | SMTP password |
| `SMTP_FROM` | No | — | Sender email address (e.g. `noreply@your-domain.com`) |

Example with Gmail:

```env
SMTP_HOST=smtp.gmail.com
SMTP_PORT=587
SMTP_USER=your-email@gmail.com
SMTP_PASS=your-app-password
SMTP_FROM=your-email@gmail.com
```