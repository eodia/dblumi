---
title: Scheduled tasks
---

The server can back up a database, run a SQL script, or test an API collection on a schedule — without a browser open.

Open **Scheduled tasks** from the user menu (top right), or right-click a connection or a database in the explorer › **Schedule a backup…** to start a backup of it. Tasks run on the server, so they are reserved to **administrators**: only they see, create, run and download them, and they see every task, with its owner. A task whose owner is no longer an administrator is disabled at its next run.

## Kinds of task

- **Backup**: dumps the tables of a connection (and database) to a file, like the explorer's **Dump** menu — structure only or structure and data, all tables or a selection, optionally compressed with gzip. SQL databases give a `.sql` file, MongoDB a mongosh `.js` script, Redis a redis-cli file.
- **SQL script**: runs a script of one or more statements on the connection and records how many statements ran and how many rows they touched. It stops at the first failing statement. Saving the task counts as confirming the statements the guardrails would otherwise ask about.
- **API collection**: runs an [API collection](/dblumi/features/api-client/#automated-tests) — all of it or one folder — with an optional environment and dataset, and the option to stop at the first failure. The run fails as soon as a request or an assertion fails; its message gives the requests and assertions passed and the first failure. Each run keeps its **JUnit XML** report, downloadable from the history. JavaScript scripts are not run on the server.

The task runs as its owner: the connection (or collection) is resolved with the owner's access each time. If the owner can no longer use the connection (connection deleted, sharing removed), the run fails and the task is disabled.

## Schedule

Pick a preset — every hour, every day, Monday to Friday, every week, every month at a given time — or type a **cron expression** with five fields:

```
┌ minute (0-59)
│ ┌ hour (0-23)
│ │ ┌ day of the month (1-31)
│ │ │ ┌ month (1-12 or JAN-DEC)
│ │ │ │ ┌ day of the week (0-6 or SUN-SAT, 7 = Sunday)
* * * * *
```

Each field takes `*`, a value, lists (`1,15`), ranges (`1-5`) and steps (`*/15`, `0-30/10`). As with the usual cron, when both the day of the month and the day of the week are restricted, either one matches. Examples: `0 2 * * *` every day at 02:00, `30 6 * * 1-5` on weekdays at 06:30, `0 */4 * * *` every 4 hours.

The schedule is read in the task's **time zone** (an IANA name such as `Europe/Paris`; the form proposes your browser's, the API defaults to `UTC`), so a daily backup at 02:00 stays at 02:00 local time across daylight-saving changes. The form shows a readable summary and the next run times.

The server checks for due tasks every 30 seconds. A run missed while the server was stopped runs once at startup, then the schedule resumes. **Run now** starts a task immediately, whatever its schedule, even when it is disabled. Runs are limited to 3 hours.

## History, files and retention

**History** lists the last 100 runs of a task with their date, status, message and, for backups and API collections, the file (dump or JUnit report) and its size, with a download link (for the owner and admins only).

Backup files and reports are written to `BACKUP_DIR/<task id>/` — by default `backups/` next to the SQLite catalog (`/data/backups` in the Docker image). **Files kept** sets how many files a task keeps: older ones are deleted after each run. Deleting a task deletes its history and its backup files.

## Several servers

With several dblumi replicas on the same catalog, each due run is claimed by one replica only. Set `TASKS_WORKER=false` on the replicas that should not run tasks; `BACKUP_DIR` must then be shared storage for downloads to work from every replica. See [Environment variables](/dblumi/self-hosting/environment-variables/#scheduled-tasks).
