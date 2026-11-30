# dblumi

**The modern SQL client with AI, built for developer teams.** Self-hosted · Open source · Team-ready

dblumi gives your team a fast, secure, collaborative SQL editor with an AI copilot built in.
Your credentials never leave your infrastructure.

[Website](https://eodia.github.io/dblumi) · [Docs](https://eodia.github.io/dblumi/guides/introduction/) · [GitHub](https://github.com/eodia/dblumi)

## Features

- **SQL editor**: auto-complete, multi-tab, streaming results, EXPLAIN, export to CSV/JSON/SQL, safety guardrails for destructive queries
- **Databases**: PostgreSQL, MySQL, Oracle, SQL Server, SQLite, Trino, Snowflake, MongoDB, Redis
- **AI copilot**: natural language to SQL, explain and optimize queries. Works with Anthropic, OpenAI, Mistral or any OpenAI-compatible endpoint (Azure OpenAI, gateway, Ollama…)
- **Teams**: shared queries and folders, version history with diff, groups and roles, SSO (GitHub, Google, Keycloak)
- **Security**: AES-256-GCM encrypted credentials, per-connection access control
- **REST API** with Swagger at `/api/docs`

## Quick start

```bash
docker run -d --name dblumi -p 3000:3000 \
  -v dblumi-data:/data \
  -e DATABASE_PATH=/data/dblumi.db \
  -e JWT_SECRET=change-me-long-random-secret \
  -e DBLUMI_ENCRYPTION_KEY=change-me-another-long-random-secret \
  eodia/dblumi:latest
```

Open http://localhost:3000 and create your admin account.

### Docker Compose

```yaml
services:
  dblumi:
    image: eodia/dblumi:latest
    ports:
      - "3000:3000"
    volumes:
      - dblumi-data:/data
    environment:
      DATABASE_PATH: /data/dblumi.db
      JWT_SECRET: ${JWT_SECRET}
      DBLUMI_ENCRYPTION_KEY: ${DBLUMI_ENCRYPTION_KEY}
      BASE_URL: https://dblumi.example.com
      # AI copilot (optional)
      ANTHROPIC_API_KEY: ${ANTHROPIC_API_KEY:-}
    restart: unless-stopped

volumes:
  dblumi-data:
```

## Main variables

| Variable | Required | Description |
|---|---|---|
| `JWT_SECRET` | Yes | Secret used to sign sessions |
| `DBLUMI_ENCRYPTION_KEY` | Yes | Key used to encrypt stored credentials |
| `DATABASE_PATH` | No | App database path (use `/data/dblumi.db` with the volume) |
| `BASE_URL` | No | Public URL (default `http://localhost:3000`) |
| `AI_PROVIDER` | No | `anthropic`, `openai`, `mistral`, `openai-compatible` or `none` (inferred from `ANTHROPIC_API_KEY` / `OPENAI_API_KEY`) |
| `AI_API_KEY` | No | Provider key (falls back to `ANTHROPIC_API_KEY`, then `OPENAI_API_KEY`) |
| `AI_MODEL` | No | Model (provider default otherwise) |
| `AI_BASE_URL` | No | Required for `openai-compatible` |
| `AI_HOURLY_QUOTA` | No | Copilot messages per person per hour (unlimited if unset) |

Full reference: [environment variables](https://eodia.github.io/dblumi/self-hosting/environment-variables/).

## Tags

- `latest`: latest release
- `X.Y.Z` / `X.Y`: pinned versions

## License

See [GitHub](https://github.com/eodia/dblumi).
