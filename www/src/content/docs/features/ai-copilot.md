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

The copilot opens from **Ask the copilot** at the top right of the title bar, or with <kbd>Ctrl</kbd>+<kbd>J</kbd> (<kbd>⌘</kbd>+<kbd>J</kbd> on macOS) from any page.

## What the copilot can do

- **Generate SQL** from a natural language description
- **Explain** a query in plain English
- **Optimize** a slow query
- **Answer questions** about your schema
- **Map columns** when importing a file into an existing table

![AI Copilot generating a SQL query from a natural language prompt](/dblumi/images/feature-ai.png)

## Fix an error

When a query fails, the results pane offers **Fix** next to **Explain with Copilot**. The server sends the model the failing statement, the error message, the database dialect and the structure of the tables the statement names (columns, types, indexes, foreign keys — the other tables by name only), and asks for the corrected statement with a one-sentence explanation. No data row is ever sent.

The correction opens as a diff (in red what ran, in green the fix):

- **Apply** replaces the statement that ran in the editor — the selection or the statement if you ran only part of the text, otherwise the whole text. `Ctrl+Z` undoes it.
- **Apply and run** also runs the corrected statement.
- **Cancel** leaves the editor untouched.

## Explain a query

**Explain** in the editor toolbar, **Explain with Copilot** in the editor's right-click menu, or `Ctrl+Shift+E` (`⇧⌘E` on macOS): the copilot explains the selection, or the statement under the cursor when nothing is selected. The explanation is streamed in a side panel, in the language of the interface: what the query does in short, step by step, then things to watch (performance, `NULL` handling, indexes that would help). As for a fix, only the SQL and the schema's structure are sent.

Fix and explain need an AI provider (the buttons are hidden otherwise), use the connection's access rights, and count against the same hourly quota as the copilot.

## Context awareness

The copilot is aware of your current query, the active table, and your database schema — so its suggestions are relevant to your actual data model.

## Attachments

Attach files to your message with the paper clip, by dropping them on the field, or by pasting a screenshot: PDF, Excel workbook (`.xlsx`), Word or PowerPoint document, text, CSV, JSON, SQL… and images. The server reads their text (one CSV per sheet for a workbook); an image goes as is to the model, which must be able to read images.

At most five files per message, 10 MB each (5 MB for an image), 20 MB in all. The text read from a file is saved with the conversation (up to 20,000 characters per file, 60,000 per message), so the model still reads it on the next turns; an image is not saved, only its name.

## Conversation history

Conversations are saved on the server, for you alone. The copilot header offers:

- **New conversation** (pen icon): empties the panel; your next message starts a new saved conversation.
- **History** (clock icon): your past conversations, most recent first, grouped by day (today, yesterday, previous 7 and 30 days, older), with their connection and database. Search their titles and messages, click one to reopen it — on its connection if it is still available to you — and carry on: the model reads the saved conversation again, not what the browser holds. Rename one with the pen (or a double-click), delete one with the bin, or delete them all.

A conversation is titled after its first question. The open conversation stays the same when you close and reopen the panel, and when you reload the page. Answers that failed are kept with their error but are not sent back to the model. Deleting a connection keeps its conversations.

## By voice

In Chrome and Edge, the field's microphone dictates the question: it is sent as soon as you stop speaking, and the answer is read aloud. Dictation uses the browser's speech recognition (Chrome and Edge send the sound to their maker's service); Firefox has none, so the microphone is not offered there.

The Stop button interrupts an answer under way.

## Test data generator

Right-click a table in the explorer › **Generate test data…**: choose a number of rows (up to 1,000) and, when an AI is configured, describe what you want in plain words (*French customers, realistic emails, dates in 2024*). The server sends the model the table's columns, types, primary and unique keys, foreign keys with existing values of the referenced columns, and a few existing rows (strings shortened); it asks for rows as JSON in batches of 25.

The rows are then checked before you see them: values are converted to the column types (numbers, booleans, dates as `YYYY-MM-DD` / `YYYY-MM-DD HH:MM:SS`), foreign keys are replaced by existing values when the model invented one, unique and primary key values that are already used are regenerated, and auto-increment / identity columns are left to the database. Rows the model does not deliver are filled with random values, and the dialog says so.

The preview shows the first 200 rows. **Insert** adds them in one transaction (all or nothing; needs the **Generate data** right and write access to the table), **Open script** puts the `INSERT` statements in a new editor tab. Without an AI (`AI_PROVIDER=none`), the same dialog generates random values from the column names and types. MongoDB and Redis are not supported.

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