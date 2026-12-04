---
title: Schema & Data Compare
---

Compare two databases and generate the SQL script that makes the **target** look like the **source**, like Navicat's *Structure Synchronization* and *Data Synchronization*.

Open it from the explorer (right-click a connection or a database › **Compare schemas…** / **Compare data…**) or from the command palette (**Compare schemas and data**).

## Choosing the sides

Each side is a connection, a database (on servers that have several) and, on PostgreSQL, SQL Server and Oracle, a schema (the default one when left empty). Both sides can be on the same connection or on two different ones, but they must use the same engine: PostgreSQL ↔ PostgreSQL, MySQL/MariaDB ↔ MySQL/MariaDB, SQL Server ↔ SQL Server, SQLite ↔ SQLite, Oracle ↔ Oracle. Only the connections you can access are listed. The ⇄ button swaps source and target.

## Schema comparison

The comparison lists the tables, views and, on PostgreSQL, enum types and sequences, with a status:

| Status | Meaning |
|---|---|
| **added** | only in the source — will be created on the target |
| **removed** | only in the target |
| **modified** | present on both sides with differences |
| **identical** | no difference |

Select an object to see its columns, primary key, indexes, unique and check constraints, foreign keys and comment side by side (type, nullability, default, auto-increment, generated column, comment and collation changes are highlighted), or both definitions of a view.

Each changed object has a checkbox: only the checked objects go into the script (**Select all** / **Deselect all**; the header counts the included objects and the statements). Next to it, the number of statements the object produces and a risk badge — the highest risk of its statements:

| Risk | When |
|---|---|
| **danger** | data loss: `DROP TABLE` / `DROP COLUMN`, narrowing type change (`varchar(255)` → `varchar(50)`, lower numeric precision, `bigint` → `int`), SQLite table rebuild, column turned into or out of a generated column (dropped and recreated) |
| **warning** | may fail on existing data: `SET NOT NULL`, new `NOT NULL` column without default, new primary key, unique, check or foreign key on a populated table, type change needing a conversion (PostgreSQL gets `USING col::type`), drop of a type or sequence still in use |
| **info** | locks or long operations: index creation (on PostgreSQL, consider `CREATE INDEX CONCURRENTLY`, not applied since it cannot run in a transaction), new enum value |

What is compared: columns (type, nullability, default, identity / auto-increment / serial, generated columns, comments; MySQL `ON UPDATE` and collation), primary keys, unique constraints and indexes, check constraints, foreign keys, table comments, views; on PostgreSQL also enum types (`CREATE TYPE` / `ALTER TYPE … ADD VALUE`) and the sequences not owned by a column.

The **Script** tab shows the migration script, in a safe order: views depending on a changed table or view (PostgreSQL, SQLite) and the foreign keys, indexes and constraints on altered columns are dropped first, removed tables are dropped children first; then types and sequences, new tables, columns added and altered, primary keys, indexes, checks and foreign keys; views are recreated at the end (those others depend on first), then unused types and sequences are dropped. Names are quoted for the dialect and qualified with the target schema; references to the source schema in view definitions are rewritten to the target schema. **Copy** puts it in the clipboard, **Open in editor** opens it in a new tab on the target, where the usual editor guardrails apply, and **Run on target…** runs the migration from dblumi (see [Running the migration](#running-the-migration)).

Options:

- **Include drops** — off by default: `DROP TABLE` / `DROP COLUMN` (and dropped views) are written as comments, so nothing is lost by mistake. Turn it on to get them as real statements.
- **Include views** — compare view definitions too.

Script generation covers PostgreSQL, MySQL/MariaDB, SQL Server, SQLite and Oracle (best effort). SQLite cannot alter a column: the table is rebuilt (new table, copy of the common columns, swap).

## Data comparison

Pick the tables to compare among the tables both sides have, then **Compare**. Rows are matched by **primary key** — a table without one, or with a different key on each side, is refused. Rows are read in chunks ordered by the key, up to a cap per table (100,000 rows by default, configurable up to 1,000,000).

For each table you get the number of identical rows, rows that differ, rows only in the source and rows only in the target, the differing columns and a sample of the differences. The script is a set of `DELETE` (rows only in the target), `INSERT` (rows only in the source) and `UPDATE` (rows that differ) for the target, with literals quoted for its dialect. Deletes come first, child tables before their parents, then inserts, parents before their children (foreign keys between the compared tables). Inserts are batched in multi-row `INSERT` statements (up to 500 rows; one row per statement on Oracle) and deletes in `WHERE key IN (…)` batches. Identity values are kept (`OVERRIDING SYSTEM VALUE` on PostgreSQL, `SET IDENTITY_INSERT` on SQL Server) and the sequences are moved past the inserted values. Deletes carry a **danger** risk (and name the tables that cascade). Columns that exist on one side only, and generated columns, are ignored.

Each table with changes has a checkbox to keep or leave out its statements, the number of statements and its risk badge.

When the cap is reached the comparison is partial: the script then only contains `UPDATE`s, since missing rows cannot be told apart from rows beyond the cap.

## Running the migration

The **Script** tab lists the statements of the script in execution order, each with its kind (create table, add column, `UPDATE`…), the object it targets and, where relevant, a risk badge (**info**, **warning**, **danger** — for instance a dropped column or a type change that may truncate data; hover it for details). Uncheck the statements to leave out; those generated as comments (drops without the “Include drops” option) are greyed out and never run. The **Full text** view still shows the whole script. **Copy**, **Export .sql** and **Open in editor** work on the checked statements.

**Run on target…** opens the migration window:

- a summary: the target connection, database, schema and environment, the number of statements per kind, and the list of risks. When at least one risk is “danger”, a confirmation box must be ticked to go on;
- the **mode**:
  - **Single transaction** (PostgreSQL, SQLite, SQL Server, whose structure changes are transactional): all or nothing, the migration is rolled back at the first error;
  - **Sequential**: statements run and are committed one by one, stopping at the first error; what ran before stays applied. It is the only mode on MySQL/MariaDB and Oracle, which commit every `CREATE` / `ALTER` / `DROP` right away;
- **Test (rollback)** (PostgreSQL, SQLite, SQL Server) runs the whole migration in a transaction and always rolls it back: you know whether it passes without changing anything;
- on a connection tagged **prod**, you must type the database (or connection) name to confirm.

The result shows each statement with its duration and the number of rows affected; the failing one is highlighted with the database message, and the following ones are marked “not run”. **Compare again** then re-runs the comparison to check that the target now matches the source.

The migration runs with your rights on the target, like a write query in the editor: it is refused on a read-only connection, and table-level [permissions](/dblumi/features/permissions/) apply. Every run (tests included) is recorded in your query history. Limits: 5,000 statements per run, 15 minutes per statement. Consider backing up the target before a large migration (for instance with a backup [scheduled task](/dblumi/features/scheduled-tasks/)).

## Limitations

- Oracle introspection is best effort (identity, virtual columns, checks and comments read when the catalog views exist).
- Not compared: triggers, functions and procedures, PostgreSQL domains, exclusion constraints, partitions, grants, collations (except a MySQL column's), comments on SQL Server and SQLite.
- Removing or reordering the values of a PostgreSQL enum type cannot be generated: the script notes it, recreate the type by hand. Before PostgreSQL 12, `ALTER TYPE … ADD VALUE` cannot run in a transaction.
- A SQLite table rebuild does not recreate its triggers.
- `CREATE INDEX CONCURRENTLY` is only suggested, never generated.
- View definitions are copied as the target database shows them; only qualified references to the source schema are rewritten.
- Inserting rows may fail when the target has `NOT NULL` columns the source does not have.
- Review the script before running it, especially type changes on populated tables.
