---
title: AI Copilot
---

dblumi includes an AI assistant that can generate, explain, and optimize SQL queries.

## Supported providers

| `AI_PROVIDER` | Reaches |
|---------------|---------|
| `anthropic` | Anthropic — every Claude model |
| `openai` | OpenAI — every GPT model |
| `mistral` | Mistral — every model served by the Mistral API |
| `openai-compatible` | Any server that speaks OpenAI's API: Azure OpenAI, a corporate gateway, a local model (Ollama, vLLM…) |
| `none` | Nothing: the copilot is off |

Bring your own API key — or run fully offline with a local model. dblumi never proxies your requests.

## What the copilot can do

- **Generate SQL** from a natural language description
- **Explain** a query in plain English
- **Optimize** a slow query
- **Answer questions** about your schema
- **Map columns** when importing a file into an existing table

![AI Copilot generating a SQL query from a natural language prompt](/dblumi/images/feature-ai.png)

## Context awareness

The copilot is aware of your current query, the active table, and your database schema — so its suggestions are relevant to your actual data model.

## Setup

The copilot is optional and configured with **environment variables** on the server — there is no in-app key entry screen. Without a provider, its buttons are hidden.

| Variable | Default | Role |
|----------|---------|------|
| `AI_PROVIDER` | `anthropic` if `ANTHROPIC_API_KEY` is set, else `openai` if `OPENAI_API_KEY` is, else `none` | `anthropic`, `openai`, `mistral`, `openai-compatible` or `none` |
| `AI_API_KEY` | `ANTHROPIC_API_KEY`, else `OPENAI_API_KEY` | the provider's key |
| `AI_MODEL` | `claude-sonnet-5-5` (Anthropic), `mistral-large-latest` (Mistral), `gpt-4.1` (the others) | the model |
| `AI_BASE_URL` | the provider's address | required for `openai-compatible` |
| `AI_HOURLY_QUOTA` | — (unlimited) | copilot messages per person per hour |
| `AI_PROVIDER_SSL_VERIFY` | `true` | `false`: the provider's certificate is not verified — its calls only |

A few examples:

```env
# Anthropic
AI_PROVIDER=anthropic
AI_API_KEY=sk-ant-...

# Mistral
AI_PROVIDER=mistral
AI_API_KEY=...

# Azure OpenAI: the deployment name as the model
AI_PROVIDER=openai-compatible
AI_BASE_URL=https://your-resource.openai.azure.com/openai/v1
AI_API_KEY=...
AI_MODEL=your-deployment

# A local model served by Ollama
AI_PROVIDER=openai-compatible
AI_BASE_URL=http://ollama:11434/v1
AI_API_KEY=ollama
AI_MODEL=llama3.2
```

`AI_BASE_URL` is what comes before `/chat/completions` (OpenAI, Mistral, `openai-compatible`). For `anthropic`, it is the address that comes before `/v1/messages` — `https://api.anthropic.com` by default.

:::note[A key is always required]
Without a key the copilot stays off, `openai-compatible` included: give `AI_API_KEY` a value even if your server does not check it.
:::

:::caution[A certificate the server does not trust]
Behind a corporate proxy that re-signs traffic, or in front of an internal server with a self-signed certificate, calls to the provider fail on a certificate error. `AI_PROVIDER_SSL_VERIFY=false` skips the check for these calls only: database connections, OAuth and SMTP keep theirs. Traffic stays encrypted but the server's identity is no longer proven — keep it to a network you control. The server reminds you at startup.
:::

Without `AI_HOURLY_QUOTA`, the copilot has no limit. With it, when someone reaches their hourly quota, the copilot tells them and invites them to try again later. The quota is counted in memory: it restarts with the server.

At startup the server logs the provider and model in use — or why the copilot is off — and lists any obsolete variable (`OLLAMA_*`, `AZURE_OPENAI_*`, `MISTRAL_*`, `*_MODEL`) still set.

### Migrating from v0.2.3

The per-provider variables were replaced in v0.2.4:

| Before | Now |
|--------|-----|
| `ANTHROPIC_API_KEY` + `ANTHROPIC_MODEL` | `AI_PROVIDER=anthropic`, `AI_API_KEY`, `AI_MODEL` (`ANTHROPIC_API_KEY` alone still works) |
| `OPENAI_API_KEY` + `OPENAI_MODEL` | `AI_PROVIDER=openai`, `AI_API_KEY`, `AI_MODEL` (`OPENAI_API_KEY` alone still works) |
| `MISTRAL_API_KEY` + `MISTRAL_MODEL` | `AI_PROVIDER=mistral`, `AI_API_KEY`, `AI_MODEL` |
| `AZURE_OPENAI_API_KEY`, `AZURE_OPENAI_ENDPOINT`, `AZURE_OPENAI_DEPLOYMENT` | `AI_PROVIDER=openai-compatible`, `AI_API_KEY`, `AI_BASE_URL=https://<resource>.openai.azure.com/openai/v1`, `AI_MODEL=<deployment>` |
| `OLLAMA_BASE_URL` + `OLLAMA_MODEL` | `AI_PROVIDER=openai-compatible`, `AI_BASE_URL=<ollama>/v1`, `AI_API_KEY=ollama`, `AI_MODEL` |

The default models changed too: set `AI_MODEL` to keep the one you used.

See [Environment variables](/dblumi/self-hosting/environment-variables/) for the full reference.