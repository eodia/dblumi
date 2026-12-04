---
title: Query Builder
---

Build a SELECT without writing it — tables, joins, filters, grouping and sorting — and watch the SQL being written as you go, highlighted, on the right.

## Opening the builder

- In the explorer, right-click a **table** (it becomes the starting table), the **Tables** folder of a schema, a **database**, or a connection without databases, then **Query builder…**.
- In the SQL editor toolbar, **Builder** opens it on the connection and database of the current tab.
- On the Overview page, **Query builder** above the ERD.

The builder is available on SQL connections (PostgreSQL, MySQL/MariaDB, SQLite, SQL Server, Oracle, Trino, Snowflake), not on MongoDB or Redis.

## Two modes

The switch in the header picks how you build the query; the builder remembers your choice.

- **Steps** — the query is a stack of steps to fill in from top to bottom, in plain words: the most guided way.
- **Visual** — the tables are drawn on a canvas and joined by linking their columns, with the clauses in tabs below.

Each mode keeps its own query. The first time you switch to **Visual**, the canvas starts from the steps already chosen.

## Steps mode

- **Data** — pick the starting table, then **Join a table**: choose the join type from its diagram (**Left**, **Inner**, **Right**, **Full**, with a sentence explaining which rows are kept), then the columns that match. Tables linked by a **foreign key** are matched for you; **Another condition** adds a column pair.
- **Filter** — add filters on any column, combined with **all (AND)** or **any (OR)**.
- **Summarize** — add **measures** (number of rows, distinct values, sum, average, minimum, maximum — each can be named), **by** one or more **groupings**. **Filter the summary** then filters on the measures (HAVING).
- **Columns** — per table, the columns to return (**All**, **None** or some), and **No duplicates (DISTINCT)**. When there is a summary, it decides the result columns.
- **Sort and limit** — add sort columns (click one to reverse it) and a row limit.

## Visual mode

### Tables and joins

The left panel lists the tables and views of the database, with a search box. **Drag** one onto the canvas or **click** it. Each table shows its columns with a checkbox; tick the ones you want in the result (or **all columns (\*)**).

- When a table lands next to a table it is linked to by a **foreign key**, the join is added for you.
- To join on other columns, **drag from a column to a column** of another table.
- The label on a link opens the join type menu: **INNER**, **LEFT**, **RIGHT** or **FULL** (FULL is not offered on MySQL, which has no FULL OUTER JOIN); the cross removes the join.
- The field in a table header sets its **alias**. Adding the same table twice gives it an alias automatically (`orders2`) — handy for self-joins.

Tables left without a join are added with `CROSS JOIN`.

### Columns

The **Columns** tab lists the selected columns, in SELECT order (arrows to reorder):

- **Alias** — `AS` name of the result column.
- **Aggregate** — COUNT, COUNT DISTINCT, SUM, AVG, MIN, MAX. **COUNT(\*)** adds a row count.
- **Sort** — ASC or DESC, and **Order** to sort on several columns (lower first).
- **Show** — untick to sort on a column without returning it.

As soon as a column has an aggregate, **GROUP BY** is written automatically with the other shown or sorted columns.

### WHERE and HAVING

The **WHERE** tab builds the filter: pick a column, an operator (`=`, `<>`, `<`, `<=`, `>`, `>=`, `LIKE`, `NOT LIKE`, `IN`, `NOT IN`, `IS NULL`, `IS NOT NULL`, `BETWEEN`, `NOT BETWEEN`) and a value. Conditions are combined with **All (AND)** or **Any (OR)**, and **Group** nests a sub-group with its own combinator, e.g. `a = 1 AND (b = 2 OR c = 3)`.

Values are written as literals for you: numbers stay bare on numeric columns, text is quoted and escaped, `null` gives `NULL`. For `IN`, separate values with commas (`a, b, 'c, d'`).

The **HAVING** tab works the same way on aggregates, to filter groups (`COUNT(*) > 10`).

### Options

- **DISTINCT** removes duplicate rows.
- **Limit** caps the number of rows, in the syntax of the database: `LIMIT n`, `SELECT TOP n` on SQL Server, `FETCH FIRST n ROWS ONLY` on Oracle.

## Running the query

The SQL preview, highlighted as in the editor, follows every change, with identifiers quoted the way the database expects. **Copy** puts it in the clipboard. Then:

- **Open in editor** opens the query in a new editor tab bound to the same connection and database, to finish it by hand or save it.
- **Run** does the same and runs it right away.

The query goes through the usual execution path: guardrails and history apply as for any query.
