---
title: Schema & ERD
---

Browse your database schema and visualize table relationships.

![Database overview with schema browser and ERD diagram](/dblumi/images/feature-schema.png)

## Schema browser

The sidebar is an explorer: connections › databases › schemas › tables, views, materialized views, functions, and the database's saved queries. Click a table to open it; a middle click opens it in a new tab. Every node has a context menu.

On a server, the context menu creates a database and **drops** one (PostgreSQL, MySQL/MariaDB, SQL Server; owner, administrator or **Manage connections** only, never the connection's own database — the sessions open on it are ended first). On PostgreSQL and SQL Server, **Edit…** on a database also **renames** it, under the same conditions: the tabs open on it and its saved queries follow the new name (MySQL/MariaDB has no rename). New queries open on a database, not on the server. **Duplicate** copies a connection you manage, password included, as a private connection in the same folder.

### Search

The search field above the explorer looks through every connection, database and API collection, not just the open ones: a table, a view or a function, a **column**, a database, a saved query, an HTTP request (name or URL) or an API folder. Connections, databases and folders that hold a match unfold on their own; the schemas load in the background (a spinner shows meanwhile). **Enter** carries the search over to the command palette.

### Command palette

`Ctrl+K` (`⌘K` on macOS) opens the palette from anywhere, even from an editor. It searches tables, views, functions, databases, connections, saved queries, API collections and requests, open tabs and commands, with tolerance for accents, typos and abbreviations (`accus` finds `account_users`), and ranks what you open often first. With an empty field it lists your recent items and open tabs.

- Start with `#` for databases and tables only, `@` for the API, `>` for commands. **Backspace** in the empty field (or **Escape**) goes back to everything.
- **Tab** on a connection, a database, a table or a collection searches inside it; on a table that lists its columns.
- The pane on the right previews the selection: a table's columns, a query's SQL, a request's URL.
- **Enter** opens the item and shows it in the explorer.

### Connection folders

File your connections in folders, nested as deep as you like: **New folder** next to the search, then drag a connection or a folder onto another one (or onto the empty space to bring it back to the top level), or use **Move to** in its context menu. Each folder has a colour and an icon — a pictogram, an emoji or an image. Folders are personal: shared connections can be filed differently by each person. Those who manage connections (administrators, holders of **Manage connections**) can also tick **Shared folder** when creating a top-level folder: everyone sees it, marked with a people icon, and a connection filed in it is filed so for everyone — unless someone files it in a folder of their own. Only they can change it, file connections in it or take them out; a shared folder shows to others only when it holds a connection they can see, and its sub-folders are shared too.

A connection also gets a colour and a pictogram, picked beside its name in the connection form; they show in the explorer and on its tabs. With the side panel folded, its column of icons lists your connections: hover for the name, click to unfold the panel on that connection.

Databases and tables get one too: **Edit…** in a database's context menu (one dialog for its name, when it can be renamed, and its look; saved together), **Colour and icon…** in a table's. They are shared by everyone who uses the connection, and only the people who manage it (its owner, an administrator, a holder of **Manage connections**) can set them; **Default** brings the usual look back.

### Sync by drag and drop

Drag a table onto another database (or a connection without databases): the sync wizard opens on that table, from one database to the other, structure and data.

## Table explorer

Click **Browse** on a table to see its rows, edit values, insert new rows, or delete records (with slide-to-confirm safety).

### Filters

**Filter** opens the filter bar: one row per condition (column, operator — `=`, `!=`, `<`, `>`, `<=`, `>=`, `LIKE`, `NOT LIKE`, `ILIKE`, `IN`, `NOT IN` with comma-separated values, `IS NULL`, `IS NOT NULL` — and value), all combined with AND. **Ctrl+Enter** applies them.

- **Plain text** shows the filters as the `WHERE` clause dblumi runs (without the keyword, identifiers and values quoted for the database), or as the `find()` filter on MongoDB, to copy or paste. Edit it and apply: a clause made of simple conditions joined by AND goes back to filter rows; anything else (`OR`, functions, subqueries…) is applied as is, as a single condition that goes through the [guardrails](/features/sql-editor/#safety-guardrails) — several statements or comments are refused.
- **History** lists the filters applied on this table (per connection and database, most recent first, 50 at most), with a search field: click one to apply it again, remove one, or clear the history. The last five also appear as suggestions when the filter bar is empty. The history is kept in the browser.

## Table structure editor

Create or modify a table directly from dblumi on PostgreSQL, MySQL/MariaDB, SQL Server, Oracle and SQLite. The editor loads the table's real structure from the database catalog and has five tabs:

- **Columns**: add, rename, retype, or drop columns, and set nullability, default, identity/auto-increment, primary key and comment. The type list matches the database. On SQL Server, renames use `sp_rename`, and defaults are named constraints (`DF_table_column`) that dblumi drops and recreates for you. Column order can be changed on MySQL and on new tables.
- **Indexes**: list the indexes with their ordered columns, uniqueness and method. Add, edit (drop + create) or drop them. Options depend on the database: method (`USING btree/gin/…`), partial `WHERE` and `CONCURRENTLY` on PostgreSQL; `NONCLUSTERED`, `INCLUDE` and filter on SQL Server. Expression indexes are shown read-only and can only be dropped.
- **Foreign keys**: list the foreign keys, then add, edit or drop them. Pick the referenced table and its columns from the schema, and set ON DELETE and ON UPDATE (Oracle has no ON UPDATE).
- **Triggers**: list the triggers with their timing, events and status, and read their definition. Create one from a template for your database (on PostgreSQL the template contains both the trigger function and the trigger), edit it (drop + create), or drop it. Enable or disable a trigger on PostgreSQL, SQL Server and Oracle.
- **Options**: table options on PostgreSQL and MySQL.

Nothing runs until you confirm. Every change becomes DDL quoted for your database. Read it in the SQL preview, along with any warnings, and slide to apply. The statements run one by one through the normal query route, so guardrails and history apply. If one fails, dblumi tells you how many were already applied.

Limitations: on SQLite, changes that require rebuilding the table (changing a column type, a primary key, or a foreign key) are listed as warnings and are not generated. MySQL and SQLite cannot disable a trigger. Changing the identity of an existing column on SQL Server or Oracle is only reported as a warning. Index introspection needs PostgreSQL 11+ and Oracle 12c+. Not available on Trino, Snowflake, MongoDB and Redis.

## Overview

**Overview** in a database's context menu (or a connection's, for databases without a database level such as SQLite) opens the overview page of that database; the header shows which connection › database it is about. `Ctrl+K` › **Overview** opens the one of the active connection. The page has two tabs: **Overview** (statistics, users, ERD) and **Monitoring**.

### Monitoring

On PostgreSQL, MySQL/MariaDB, SQL Server and Oracle, **Monitoring** shows what is happening on the server, refreshed every 5 seconds (pause it, or refresh by hand):

- **Slow queries**: the queries running for longer than a threshold (1 s to 5 min), longest first.
- **Locks**: who waits for whom — each blocked session under the session that holds the lock, with the lock mode and object.
- **Sessions**: every session (dblumi's own excepted), the active ones only by default, with **This database only** and a text filter.

Each query can be expanded, copied or opened in the editor. **Cancel the query** (PostgreSQL, MySQL/MariaDB) and **Kill the session** (also SQL Server and Oracle) ask for a slide to confirm and are reserved to those who manage the connection (owner, administrator, **Manage connections**). Seeing the sessions needs the database's own rights to read them (`pg_read_all_stats`, `PROCESS`, `VIEW SERVER STATE`, `SELECT_CATALOG_ROLE`…). Other databases show that monitoring is not available.

## ERD diagram

The Overview page includes an Entity Relationship Diagram of your database. It shows all tables and their columns at a glance, with an arrow for each foreign key.

- **Drag** tables to arrange them: positions are remembered per connection and database (in the browser). **Auto layout** places referenced tables to the left of the tables that point to them.
- **Export** saves the diagram as PNG or SVG, in the current theme.
- **Query builder** opens the [visual query builder](../query-builder/) on the same database.

### Editing the schema from the diagram

On PostgreSQL, MySQL/MariaDB, SQLite, SQL Server and Oracle, **Edit** turns the diagram into a schema editor:

- **New table** — name, then columns with type, default, nullable and primary key.
- **+** on a table header adds a column; hover a column to **edit** it (rename, type, nullable, default) or **drop** it; the bin on the header **drops the table**.
- **Drag from one column to another** to create a foreign key. The dialog shows which table holds the key (use **Swap** to reverse), lets you add column pairs, name the constraint and pick ON DELETE / ON UPDATE.
- **Click a relation** to drop its foreign key.

Nothing runs straight away: each action shows the generated SQL (copy it or open it in the editor if you prefer), then runs it through the normal query path, so the connection's guardrails apply. Destructive changes (drops) need a slide to confirm, and a guardrail warning asks for one more confirmation. The diagram refreshes once the change is applied.

Limits of the databases themselves:

- SQLite cannot change a column (only rename it) nor add or drop a foreign key on an existing table: recreate the table instead.
- MySQL changes a column type or nullability with `MODIFY COLUMN`, which restates the whole column: set the default again in the dialog or it is lost.
- SQL Server stores a default as a named constraint: remove it from the structure editor.
- Oracle has no ON UPDATE action.