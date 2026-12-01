<p align="center">
  <img src="www/public/logo-dblumi.svg" alt="dblumi" height="60" />
</p>

<p align="center">
  <strong>The modern SQL client with AI, built for developer teams.</strong>
</p>

<p align="center">
  Self-hosted &middot; Open source &middot; Team-ready
</p>

<p align="center">
  <a href="https://eodia.github.io/dblumi"><strong>Website</strong></a> &middot;
  <a href="https://eodia.github.io/dblumi/guides/introduction/"><strong>Docs</strong></a> &middot;
  <a href="https://discord.gg/2uTk5X9B"><strong>Discord</strong></a>
</p>

---

## What is dblumi?

dblumi is a **self-hosted database client** that gives your team a fast, secure, collaborative SQL editor with an AI copilot built in. Your credentials never leave your infrastructure.

<p align="center">
  <img src="docs/hero-screenshot.png" alt="dblumi SQL editor" width="900" />
</p>

## Features

**SQL Editor**
- Syntax highlighting & auto-complete for PostgreSQL, MySQL, Oracle, SQL Server, SQLite, Trino, Snowflake (the PostgreSQL grammar is used for SQLite, Trino and Snowflake)
- MongoDB with mongosh syntax (`db.orders.find({ total: { $gt: 100 } }).sort({ at: -1 })`, `aggregate`, writes, indexes) — parsed, never evaluated
- Redis with redis-cli syntax (`HGETALL user:42`, `SCAN 0 MATCH user:*`), key prefixes browsed as tables, keys edited in the grid
- 4 levels of safety guardrails (destructive query detection + confirmation)
- EXPLAIN plan analysis, streaming results, multi-tab
- Export to CSV, JSON, SQL

**AI Copilot**
- Generate SQL from natural language, explain & optimize queries
- Schema-aware context for accurate suggestions
- Supports Anthropic Claude, OpenAI, Azure OpenAI, Mistral, and local Ollama
- Bring your own API key - your data stays private

**Team Collaboration**
- Save, organize & share queries in folders
- Pin frequently used queries
- Groups with role-based access control (Admin / Editor / Viewer)
- SSO: GitHub, Google, Keycloak (OIDC)

**Version History & Timeline**
- Full version history for every saved query
- Side-by-side diff to compare any two versions
- One-click restore to roll back to a previous version
- Custom labels to tag important milestones

**REST API & Swagger**
- Full REST API — every action in the UI is available programmatically
- Interactive Swagger documentation at `/api/docs`
- Automate workflows, integrate with CI/CD, or build custom tooling
- OpenAPI spec for code generation in any language

**Schema & ERD**
- Interactive schema browser with search
- Table explorer with inline editing
- Auto-generated entity-relationship diagrams
- Structure editor for columns and types

**Security**
- 100% self-hosted - nothing in the cloud
- AES-256-GCM encrypted credentials at rest
- JWT sessions with token revocation
- Per-connection access control
- Password change & forgot password (with email reset via SMTP)
- Password strength indicator

## Quick Start

### Docker (recommended)

```bash
curl -o docker-compose.yml https://raw.githubusercontent.com/marcjamain/dblumi/main/docker-compose.yml
```

Create a `.env` file (see `.env.example` for all options):

```env
JWT_SECRET=your-long-random-secret
DBLUMI_ENCRYPTION_KEY=another-long-random-secret
```

Start:

```bash
docker compose up -d
```

Open [http://localhost:3000](http://localhost:3000) and create your admin account.

### From source

Requirements: Node.js 22+ and pnpm 9+ (web app), Rust stable (server)

```bash
git clone https://github.com/eodia/dblumi.git
cd dblumi
cp .env.example .env   # then set JWT_SECRET and DBLUMI_ENCRYPTION_KEY
pnpm install
pnpm dev
```

The app runs on `http://localhost:5173` (frontend) and `http://localhost:3000` (server).
The server reads `.env` from the repository root. Oracle connections need the
[Oracle Instant Client](https://www.oracle.com/database/technologies/instant-client.html)
and a build with `--features oracle` (the Docker image includes both).

## Architecture

```
dblumi/
  src/
    server/     Rust server (axum): REST API, WebSocket collaboration, SQLite or PostgreSQL catalog, database drivers
    web/        React + TypeScript + Tailwind + shadcn/ui
    shared/     Shared types & utilities
  www/          Documentation site (Astro Starlight)
```

| Layer    | Stack |
|----------|-------|
| Frontend | React, TypeScript, CodeMirror, TanStack Query, Tailwind CSS, shadcn/ui |
| Backend  | Rust, axum, tokio, SQLite or PostgreSQL (app data) |
| DB Drivers | tokio-postgres, mysql_async, sibyl (Oracle Instant Client), tiberius, SQLite, Trino and Snowflake REST, mongodb, redis |
| Infra    | Docker (Debian bookworm-slim) |

## Environment Variables

| Variable | Required | Description |
|----------|----------|-------------|
| `JWT_SECRET` | Yes | Secret for signing JWT tokens |
| `DBLUMI_ENCRYPTION_KEY` | Yes | Key for encrypting database credentials |
| `DATABASE_PATH` | No | SQLite database path (default: `./data/dblumi.db`) |
| `DATABASE_URL` | No | A PostgreSQL 16+ catalog instead of the SQLite file (`postgres://…`); see `docker-compose.postgres.yml` |
| `SQLITE_ALLOWED_DIR` | No | When set, SQLite connections may only open files inside this directory (dblumi's own database is always refused) |
| `BASE_URL` | No | Public URL (default: `http://localhost:3000`) |
| `GITHUB_CLIENT_ID` | No | GitHub OAuth client ID |
| `GITHUB_CLIENT_SECRET` | No | GitHub OAuth client secret |
| `GOOGLE_CLIENT_ID` | No | Google OAuth client ID |
| `GOOGLE_CLIENT_SECRET` | No | Google OAuth client secret |
| `KEYCLOAK_ISSUER` | No | Keycloak issuer URL |
| `KEYCLOAK_CLIENT_ID` | No | Keycloak client ID |
| `KEYCLOAK_CLIENT_SECRET` | No | Keycloak client secret |
| `SMTP_HOST` | No | SMTP server for password reset emails |
| `SMTP_PORT` | No | SMTP port (default: `587`) |
| `SMTP_USER` | No | SMTP username |
| `SMTP_PASS` | No | SMTP password |
| `SMTP_FROM` | No | Sender email address (e.g. `noreply@your-domain.com`) |

See the full reference in the [docs](https://eodia.github.io/dblumi/self-hosting/environment-variables/).

## Supported Databases

| Database   | Status |
|------------|--------|
| PostgreSQL | Stable |
| MySQL      | Stable |
| Oracle     | Stable — Oracle Database 12.1+, through Oracle Instant Client 21 (bundled in the Docker image) |
| SQLite     | Stable |
| Trino      | Stable |
| MongoDB    | Beta — host, or `mongodb://` / `mongodb+srv://` URI (Atlas, replica sets) |
| SQL Server | Beta — SQL Server 2016+ and Azure SQL; `server\instance` for named instances |
| Snowflake  | Beta — password or key-pair authentication, warehouse and role per connection |
| Redis      | Beta — Redis 5+, `redis://` / `rediss://` URLs; key prefixes shown as tables |

## Development

```bash
# Install dependencies
pnpm install

# Start dev servers (Rust server + frontend)
pnpm dev

# Type checking
pnpm typecheck

# Run tests
pnpm test

# E2E tests
pnpm test:e2e

# Build for production
pnpm build
```

## Contributing

Contributions are welcome! Please open an issue first to discuss what you'd like to change.

1. Fork the repository
2. Create your feature branch (`git checkout -b feat/amazing-feature`)
3. Commit your changes
4. Push to the branch
5. Open a Pull Request

## License

[AGPL-3.0](LICENSE)

---

<p align="center">
  Built with care by <a href="https://github.com/marcjamain">Marc Jamain</a>
</p>
