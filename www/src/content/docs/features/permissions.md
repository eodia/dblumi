---
title: Permissions
description: Groups, admin rights, data access per connection, database, schema or table, column masking and row filters.
---

Permissions are given to **groups**, never to one person at a time, and they **add up**: a user gets the union of what all their groups give. They are set in **Administration › Permissions** (user menu, top right).

## Groups

Two groups always exist:

| Group | Role |
|---|---|
| **Administrators** | every right, and full access to every *shared* connection. Nothing to set on it. The first account of a new install joins it |
| **Everyone** | every user belongs to it, implicitly; its member list can't be edited. Whatever you give it, everyone gets |

Both can be renamed, not deleted. Create your own groups in **Administration › Groups** (see [Groups](/dblumi/admin/groups/)), and give broad access to dedicated groups rather than to **Everyone**.

Whoever **owns** a connection always has full access to it: they can edit, share and delete it, and grant permissions on it, without any right.

## Admin rights

The **Admin rights** tab is a matrix of groups × rights:

| Right | Allows |
|---|---|
| **Create connections** | add connections of one's own (and duplicate one). **Everyone** has it by default |
| **Manage connections** | edit, delete and share every connection one can see, and keep the [shared folders](/dblumi/features/schema-erd/) |
| **Manage users** | users, groups, members and attributes — not the members of **Administrators** |
| **Manage permissions** | data access of groups, and their admin rights |
| **Generate data** | AI test-data generation |

Only an administrator can give or take **Manage users** and **Manage permissions**. Features a user has no right for are hidden from them.

## Data access

The **Data access** tab sets, for one group, its access to a whole **connection**, then refines it per **database**, **schema** or **table** (expand the connection).

| Access | Allows |
|---|---|
| **None** | nothing: the connection is invisible, the table is hidden from the explorer |
| **Restricted** | `SELECT`, under the group's column and row rules |
| **Read** | `SELECT` |
| **Write** | `SELECT`, `INSERT`, `UPDATE`, `DELETE`, `MERGE` |
| **Full** | everything, structure included (`CREATE`, `ALTER`, `DROP`, `TRUNCATE`…) |

How the effective access is found:

- **Within a group**, the most specific setting wins: table, then schema, then database, then connection. **Inherited** removes the setting at that level and takes the one above; the picker shows which.
- **Across groups**, the most permissive wins. If another group of the user reads a table in full, the column and row rules of a restricted group don't apply.
- Setting **None** on a whole connection also removes the group's finer settings and rules on it.

Sharing a connection with a group (connection settings › **Groups**) gives that group **Full** access to it, which you can then refine here. Removing the group from the share deletes all its permissions on that connection. A direct share with a user still gives that user full access.

## Columns

On a table where the group's access is **Restricted**, expand the table to set each column:

| Column | Effect |
|---|---|
| **Visible** | the value as is (default) |
| **Masked** | the column is still there, but its value is replaced by a **mask**: an SQL expression run by the database, `'****'` by default. It may use other columns of the row, e.g. `substr(email, 1, 2) \|\| '***'` (500 characters at most, no `;`, `--` or `/*`) |
| **Hidden** | the column no longer exists for the group: absent from the explorer and `SELECT *`, refused if named |

When several groups of a user are restricted on the same table, the most permissive column rule wins (visible, then masked, then hidden).

## Rows

A restricted table can also carry a **row filter** per group: conditions on its columns, combined by **all conditions** (AND) or **any condition** (OR). Operators: `=`, `≠`, in, not in, `>`, `≥`, `<`, `≤`, contains (case-insensitive), is empty, is not empty.

A value can cite an **attribute of the user who reads**:

```text
region   =        {{user.region}}
channel  in       web, {{user.channels}}
seller   =        {{user.email}}
```

- `{{user.id}}`, `{{user.email}}` and `{{user.name}}` always exist. Other attributes are set per user in **Administration › Users** (edit a user › **Attributes**).
- For in and not in, type each value and press Enter: a value may hold commas.
- An attribute holding commas (`EU, US`) counts as several values: use it with `=` or in.
- **Fail-closed:** a condition citing an attribute the user doesn't have, or a column that doesn't exist, is false — the user sees no rows.
- With several restricted groups, a row is visible if *any* of their filters accepts it; a restricted group without a filter sees every row.

## What restricted users can run

Users who are neither owner, directly shared, administrator nor **Full** on the whole connection have each statement parsed and checked against the level it needs (`SELECT` needs read, DML needs write, anything else needs full). Tables under column or row rules are rewritten into a sub-query that applies them. Are refused:

- several statements in one run, and SQL that can't be parsed;
- unknown or unauthorized tables, and references to another database;
- writes on a **Restricted** table — restricted never allows writing;
- functions outside a list of common scalar and aggregate functions, table functions and procedure calls;
- statements other than `SELECT`, DML and known DDL (`SET`, `GRANT`, `COPY`…).

The same checks cover the data grid, exports and dumps (refused on restricted tables), `EXPLAIN`, the structure editor (needs full), compare, ERD, the query builder and notebook, the AI copilot (it only sees the filtered schema) and AI data generation (needs write on the table). Features that can't be checked, such as the database users screen, are refused to restricted users.

[Scheduled tasks](/dblumi/features/scheduled-tasks/) run on the server and are reserved to **administrators**; a task is disabled if its owner is no longer one.

:::note[MongoDB and Redis]
Only access to the **whole connection** applies: read allows read commands, write allows data-changing commands, full allows everything. Database, schema or table settings, **Restricted**, and column or row rules are not available.
:::

:::note[API collections]
An [API collection](/dblumi/features/api-client/) is shared and configured like a connection, on the whole collection only: **Read** lets people view it and send GET, HEAD and OPTIONS requests, **Write** lets them edit requests, folders and environments and send anything.
:::

## Single sign-on groups

With [`OIDC_GROUPS_CLAIM`](/dblumi/self-hosting/environment-variables/) set (e.g. `groups`), each SSO sign-in reads the user's groups from that claim and matches them **by name** to existing dblumi groups (a leading `/` of Keycloak group paths is ignored). The user's custom groups are replaced by the matches; groups are never created. A match on `Administrateurs` — the stored name of the **Administrators** group, unless you renamed it — makes the user an administrator, and sync never removes that. Unset, memberships are left alone. See [Auth & SSO](/dblumi/self-hosting/auth-sso/).

## Upgrading from roles

Before 0.3.0, users had a role (admin, editor or viewer). On upgrade:

- admins join **Administrators**;
- **Everyone** gets **Create connections**, which every role had;
- if there were editors, an **Éditeurs** group is created with **Generate data**, and every editor joins it;
- viewers keep their own connections, shares and saved queries through **Everyone**;
- each connection shared with a group becomes a **Full** access of that group on the connection.

## Limitations

- Administrators don't see other users' private (unshared) connections, in the list or in the permissions.
- Masks are SQL written by those who can grant, inserted as is.
- Restricted users are limited to a fixed list of common functions; vendor-specific ones outside it are refused.
