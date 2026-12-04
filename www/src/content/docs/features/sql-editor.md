---
title: SQL Editor
---

The SQL editor is the core of dblumi. It supports PostgreSQL, MySQL, SQL Server, Oracle, SQLite, Trino, and Snowflake with syntax highlighting, auto-complete, and real-time result streaming — and speaks mongosh on MongoDB and redis-cli on Redis.

![SQL editor with syntax highlighting and query results](/dblumi/images/feature-editor.png)

## Key features

- **Syntax highlighting** for PostgreSQL, MySQL, SQL Server (T-SQL), Oracle, SQLite, Trino, and Snowflake SQL (the PostgreSQL grammar is used for SQLite, Trino, and Snowflake), mongosh commands, and redis-cli commands
- **Auto-complete** for table names, column names, and SQL keywords
- **Find and replace** — `Ctrl+F` finds, `Ctrl+R` (or `Ctrl+H`) also replaces: match case (`Alt+C`), whole word (`Alt+W`), regular expression (`Alt+R`), match count, `Enter` / `Shift+Enter` for the next or previous match, `Ctrl+Alt+Enter` to replace all. The same widget is in the API client's editors
- **Several cursors** — `Ctrl+D` adds the next occurrence, `Ctrl+Shift+L` all of them, `Alt`+drag selects a column
- **Run selection** — select part of a query and run only that
- **AI explain and fix** — `Ctrl+Shift+E` explains the selection or the statement under the cursor; a failing query offers **Fix** (see [AI Copilot](/dblumi/features/ai-copilot/#fix-an-error))
- **Streaming results** — rows appear as they come, no waiting for the full result set
- **Query history** — every query you run is recorded on the server and can be found again from any browser (see [Query history](#query-history))
- **Export results** — download as CSV, JSON, or SQL

## Query history

Each statement you run from the editor — alone or as part of a script — is recorded on the server with its connection and database, status (succeeded, failed, or cancelled when you left before the end), duration, and row count. Next pages, grid sorts, and opening a table are not recorded again.

Open the **History** panel with the clock icon in the editor tab bar, or from the command palette (`Ctrl+K`). There you can:

- search the SQL text, and filter by connection (the current one by default) and status;
- open a query in a new tab on its connection, insert it into the current editor, or copy it;
- delete an entry, or clear the history (of the selected connection, or all of it).

The Overview shows the latest queries of the current connection in its **Recent** tab.

The history is personal: nobody else, admins included, can read it through the app. Only the SQL text is stored, never the results. A deleted connection keeps its history under its last name. Each user keeps the 5,000 newest entries by default; the administrator sets this with [`QUERY_HISTORY_LIMIT`](/dblumi/self-hosting/environment-variables/) (`0` turns the recording off).

The history that earlier versions kept in the browser is moved to the server the first time you open dblumi.

## Safety guardrails

dblumi detects potentially destructive queries and warns you before execution:

| Level | Color | Examples |
|-------|-------|---------|
| 1 | Blue | INSERT, UPDATE, DELETE |
| 2 | Yellow | Bulk updates without WHERE |
| 3 | Orange | DROP, TRUNCATE |
| 4 | Red | DROP DATABASE, DROP SCHEMA |

You must explicitly confirm before a flagged query runs.

## Execution plan

**Explain** (next to **Run**, and in the results bar) shows how the database will run the selection — or the first statement of the editor — as a tree instead of raw `EXPLAIN` text. It is available on PostgreSQL, MySQL / MariaDB, SQLite, SQL Server and Oracle; Trino, Snowflake and MongoDB keep the plain `EXPLAIN` text toggle.

| Database | How the plan is read |
|----------|----------------------|
| PostgreSQL | `EXPLAIN (FORMAT JSON)` |
| MySQL / MariaDB | `EXPLAIN FORMAT=JSON` |
| SQLite | `EXPLAIN QUERY PLAN` (no costs: operations and indexes only) |
| SQL Server | `SET SHOWPLAN_XML ON` — the statement is compiled, not run |
| Oracle | `EXPLAIN PLAN FOR` then `PLAN_TABLE` |

Each node shows its operation, the table and index it uses, the estimated rows, its cost and a bar with its share of the whole plan (the cost of the node alone, without its children). The most expensive nodes are highlighted, and warnings point at:

- full table scans on large tables,
- estimates more than 10× off the actual row count,
- sorts or hashes spilling to disk,
- nested loops running thousands of times,
- joins without predicate and missing statistics (SQL Server).

Click or hover a node to see all of its properties; **Raw** shows the original JSON, text or XML, ready to copy. Use the arrow keys to move in the tree and expand or collapse nodes; the close button brings the results back.

### Explain with ANALYZE

On PostgreSQL and MySQL 8.0.18+, **Explain with ANALYZE** (the arrow next to **Explain**) runs the statement to measure real times, rows and loops. The bars then show each node's share of the measured time. The statement runs inside a transaction that is rolled back, after a confirmation: writes are undone, except MySQL DDL, non-transactional tables (MyISAM…), sequences and external side effects.
