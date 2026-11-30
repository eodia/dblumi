---
title: Environment variables
---

## Core

| Variable | Required | Default | Description |
|----------|----------|---------|-------------|
| `JWT_SECRET` | Yes | — | Secret key for signing JWT tokens. Use a long random string. |
| `PORT` | No | `3000` | Port the server listens on |
| `DATA_DIR` | No | `./data` | Directory for the SQLite database and encrypted credentials |

## Authentication

| Variable | Required | Description |
|----------|----------|-------------|
| `GITHUB_CLIENT_ID` | No | GitHub OAuth app client ID |
| `GITHUB_CLIENT_SECRET` | No | GitHub OAuth app client secret |
| `GOOGLE_CLIENT_ID` | No | Google OAuth client ID |
| `GOOGLE_CLIENT_SECRET` | No | Google OAuth client secret |
| `KEYCLOAK_URL` | No | Keycloak base URL |
| `KEYCLOAK_REALM` | No | Keycloak realm |
| `KEYCLOAK_CLIENT_ID` | No | Keycloak client ID |
| `KEYCLOAK_CLIENT_SECRET` | No | Keycloak client secret |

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