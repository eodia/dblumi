---
title: API Client
---

dblumi ships an HTTP client in the spirit of [Bruno](https://www.usebruno.com/): you keep your API requests in **collections**, send them, read the response and check that it is right. Calls leave **from the dblumi server**, not from the browser: no CORS, and internal APIs are reachable just like databases.

## Create a collection

Explorer **+** button › **API collection**, in the API group of the connection dialog's sidebar. A collection has a name, an optional **base URL** (available in requests as `{{baseUrl}}`), an environment tag (prod, staging, dev…), a colour and a pictogram, TLS certificate verification and a timeout (30 s by default).

A collection lives in the explorer like a connection: it can be filed in personal or shared folders, coloured, duplicated, shared with people or groups, and deleted the same way. It holds **folders** and **requests**, each tagged with the colour of its method (GET, POST, PUT, PATCH, DELETE…).

## Edit and send a request

Right-click a collection or folder › **New request**, or double-click a request: it opens in a tab.

- The top bar: method, URL, active **environment** and **Send** (`Ctrl+Enter`). `Ctrl+S` saves.
- **Params**: the query string, kept in sync with the URL.
- **Body**: JSON, text, XML, form (`x-www-form-urlencoded`), multipart (with files), GraphQL (query and variables) or **binary file** (pick a file or drop it on the zone, 5 MB max; its type becomes the `Content-Type` unless you set that header). The body, script and test editors are the SQL editor's: several cursors (`Ctrl+D` next occurrence, `Ctrl+Shift+L` all of them, `Ctrl+Alt+↑/↓`, `Ctrl+click`), column selection with `Alt`+drag, `Alt+L` to select the line, `Shift+Alt+↑/↓` to copy it, `Alt+↑/↓` to move it.
- **Headers**: common names (`Content-Type`, `Authorization`…) and their usual values are suggested as you type.
- **Auth**: inherited, none, Bearer, Basic or API key (header or query parameter).
- **Vars**: before the request (values computed from other variables) and after the response (`res.body.token`, `res.headers['x-total']`…), kept for the following requests.
- **Script** and **Tests**: JavaScript with the `dblumi` object:
  - `dblumi.vars.get/set/has/unset` — variables kept for the following requests of the collection;
  - `dblumi.env.get/set/has/unset` — the selected environment;
  - `dblumi.request` (`setHeader`, `setUrl`, `setBody`…), `dblumi.response` (`status`, `body`, `headers`, `getHeader()`);
  - `dblumi.test()`, `dblumi.expect()` (chai-like), `dblumi.interpolate('{{x}}')`, `dblumi.sleep(ms)`;
  - `dblumi.iteration` — `{ index, count, data }`, the current [runner iteration](#runner-and-datasets) and its dataset row (`{ index: 0, count: 1, data: {} }` outside the runner);
  - `await dblumi.db.query(connection, sql, params?, { database? })` → `{ rows, columns, rowCount, truncated }` and `await dblumi.db.one(…)` (the first row, or `null`) — query one of your dblumi databases.

  For example `dblumi.vars.set('token', dblumi.response.body.access_token)`. Scripts written for Bruno (`bru.setVar`, `req`, `res`, `test()`, `expect()`) or Postman (`pm.globals.set("token", pm.response.json().access_token)`, `pm.environment`, `pm.test`…) work as is; `pm.globals`, `pm.collectionVariables` and `pm.variables` are the variables of the collection, and `pm.sendRequest` is not available. Scripts run in your browser, isolated in a sandbox with no access to the network or the page.

    `dblumi.db` checks in the database the effect of an API call. For example, in the **Tests** of `POST /users`:

    ```js
    const u = await dblumi.db.one('Recette', 'select * from users where email = $1', [res.body.email])
    test('user created', () => expect(u).to.not.equal(null))
    ```

    `connection` is the name of the connection (case-insensitive) or its id. `$1`, `$2`… are replaced by the parameters, written as literals of the connection's language (strings quoted and escaped, numbers, booleans, `null`, objects as JSON); MongoDB connections take their usual `db.users.findOne({ email: $1 })` syntax. The query goes through dblumi like in the SQL editor: your rights on the connection and its guardrails apply, and a statement the guardrails would ask you to confirm fails instead. At most 1,000 rows are returned (`truncated` is then `true`, with a warning in the console), and the queries of a script have 30 seconds in all.
- **Assert**: code-free rules such as `res.status` `eq` `200`.
- **Docs**: a Markdown note.

The response shows the status, duration and size, the body (pretty JSON, images, and a **table** when it is a list of objects), the headers, the test results and the request as it was sent.

Binary responses are kept intact and previewed by type: images, PDF, audio and video play in the panel; HTML shows in an isolated frame (no scripts) with a **Preview** / **Source** toggle; any other file (zip, docx…) gets a card with its type, size, name and a hex dump of the first 512 bytes. **Download** uses the name from `Content-Disposition`, or an extension matching the type; **Copy** copies the base64. In scripts and tests, `res.body` is `null` for a binary response: use `res.bodyBase64` (absent beyond 5 MB) and `res.size` / `res.getSize()` (also on `dblumi.response`, and `pm.response.responseSize`).

Folders and the collection have their own headers, auth, variables, scripts and tests, applied to every request they contain.

**Generate with Copilot** writes a request from a description — with, if you ask for them, variables taken from the response, assertions, scripts and tests using the `dblumi` API — when [AI is configured](/dblumi/features/ai-copilot/).

## Environments and variables

Right-click the collection › **Environments…**. Each environment has its variables; a **secret** variable is encrypted on the server, never sent back to the browser, and masked in the history and in the displayed request.

**Personal values.** The **Personal value** column (collection variables and each environment) lets you set your own value for a variable: it is encrypted on the server, never shown again, and replaces the shared value for your sends only — nobody else sees or uses it, even another member of the collection. Read access is enough, so a read-only user can call the API with their own token. A personal value is always treated as a secret (masked in the response echo and the history). Leave a secret's shared value empty to mean "everyone sets their own": the row then shows **Personal value required** until you set yours, and sending is blocked with a message naming the missing `{{variables}}`. Personal values apply to existing, enabled collection and environment variables (not folder variables); they are removed with your account, the environment or the collection. Scheduled API runs use the personal values of the task's owner.

The eye button reveals a secret while you type it; a stored secret is never displayed. When the **Auth** or **Headers** tab holds a plain-text credential (bearer token, basic password, API key, `Authorization` header…), **Convert to secret** moves it into a new secret variable of the collection and replaces it with `{{name}}`.
Use them as `{{name}}` in the URL, params, headers, body and auth. When a name is defined in several places, the closest wins: variables set by a script or after a response, then request variables, then folders (the nearest first), then environment, then collection, then `{{baseUrl}}` — Bruno's order: a folder can override an environment value for the requests it holds. Environments belong to the collection: the one selected applies to all its folders. Dynamic variables exist too: `{{$guid}}`, `{{$timestamp}}`, `{{$isoTimestamp}}`, `{{$randomInt}}`. A known variable shows in green, an unknown one in red; hovering it shows its value.

## Run a collection

Right-click the collection or a folder › **Run…**: requests are sent one after another with the chosen environment, and the runner shows each one's status, duration and passed or failed tests.

## Runner and datasets

The runner is an API test runner:

- **Iterations** repeats the whole run (without a dataset), **Delay** waits between requests, and **Stop on first failure** stops as soon as a request fails (HTTP error, failed test or assertion, script error).
- Results are grouped by iteration, with a summary (requests, tests passed and failed, duration) and an **All** / **Failed** filter. **Re-run failed** runs again only the requests that failed, in their iteration.
- **Report** exports the results as **JUnit XML** (one test suite per iteration, for a CI) or as a self-contained **HTML page**.

A **dataset** drives the runner with data: one iteration per row. During its iteration, each column becomes the variable `{{column}}`, which takes priority over every other variable (runtime, request, folders, environment, collection). In scripts, `dblumi.iteration.data.column` gives the value, `dblumi.iteration.index` the iteration (from 0) and `dblumi.iteration.count` their number.

For example, with this dataset:

```csv
email,password
alice@example.com,s3cret
bob@example.com,hunter2
```

the login request with the body `{ "login": "{{email}}", "password": "{{password}}" }` is sent once for Alice, then once for Bob.

Right-click the collection › **Datasets…** (or **Manage datasets** in the runner) to create, rename, duplicate and delete datasets. Each one is an editable table:

- add, rename (double-click the header), move (drag the header) and delete columns; add and delete rows;
- edit cells with the keyboard: arrows, **Tab**, **Enter** or **F2** to edit, typing replaces the value, **Delete** clears it, **Ctrl+C** copies;
- **paste a block copied from Excel** or a spreadsheet: it fills the table from the selected cell and adds the rows and columns it needs (on an empty table, its first line gives the column names);
- **drop a file** on the table, or **Import** it: CSV (`;`, `,` or tab delimiter detected, quoted values supported), JSON (array of objects) or Excel `.xlsx` (first sheet). When the table already has rows, choose **Replace** or **Append the rows**;
- **Export as CSV**, and **Save** (or **Ctrl+S**).

In the runner, the **Dataset** list offers the saved datasets, or **Import a file for this run…** to use a file without saving it. The **?** next to it sums all this up.

Datasets are saved with the collection, so they are also available for server-side runs (CI, scheduled tasks).

## Automated tests

The server can run a collection by itself, without a browser: `POST /api/v1/api-collections/<id>/run`. It sends the requests in the same order as the runner, applies the variables taken from responses (`vars.post`) and the declarative **assertions**, and returns a JSON report (summary, then each request with its status, duration and assertions). Its optional JSON body takes the runner's options: `folderId`, `requestIds`, `environmentId`, `datasetId` (one iteration per row), `iterations` (1 to 1000), `delayMs` (capped at 10 s) and `stopOnFailure`. Add `?format=junit` to get a **JUnit XML** report instead: one test suite per request sent, one test case per assertion, failures with their message.

The run uses the caller's access: with read-only access, requests other than `GET`, `HEAD` and `OPTIONS` are skipped. It accepts [integration tokens](/dblumi/features/rest-api/), so a CI can call it. Example GitHub Actions job:

```yaml
jobs:
  api-tests:
    runs-on: ubuntu-latest
    steps:
      - name: Run the API collection
        env:
          DBLUMI_TOKEN: ${{ secrets.DBLUMI_TOKEN }}
        run: |
          curl -sf -H "Authorization: Bearer $DBLUMI_TOKEN" -X POST \
            -H "Content-Type: application/json" -d '{"environmentId": "<env id>"}' \
            "https://dblumi.example.com/api/v1/api-collections/<collection id>/run?format=junit" \
            -o junit.xml
      - name: Publish the results
        uses: mikepenz/action-junit-report@v4
        if: always()
        with:
          report_paths: junit.xml
          fail_on_failure: true
```

The call answers `200` even when tests fail: read `summary.failed` in the JSON, or the `failures` of the JUnit report.

A [scheduled task](/dblumi/features/scheduled-tasks/) of kind **API collection** runs a collection on a schedule and keeps each JUnit report.

**Limitation:** JavaScript pre-request and post-response **scripts and tests** (`dblumi.*`, `pm.*`) are not run on the server; the report lists the affected requests in `warnings`. Use variables taken from the response and assertions for checks that must run in a CI or a scheduled task.

## History

Every send is recorded in your history of the collection (method, URL, status, duration, size; secrets masked). One click reopens the call in a new tab.

## Import and export

Right-click a collection › **Import…** (or **+** › **Import a collection** for a new one) accepts:

- a **Bruno** collection folder (`.bru` files) or its JSON export;
- a **Postman** v2.0 / v2.1 collection (`pm.*` scripts are translated on a best-effort basis);
- an **Insomnia** export;
- an **OpenAPI** 3 or Swagger 2 description, in JSON or YAML, from a file or from a **URL** (the **URL** tab: the dblumi server downloads the document, up to 10 MB);
- a pasted **cURL** command.

File bodies (cURL `--data-binary @file` or `-T file`, Postman `file` mode, Bruno and Insomnia file bodies) become the binary mode with only the file name: pick the file again before sending.

**Export** produces a Postman v2.1 or Bruno JSON collection, or an **OpenAPI 3** document (JSON or YAML): a `{{baseUrl}}`-style variable at the start of URLs becomes the server, `:id` and `{{id}}` path segments become path parameters, and the request body schema is inferred from the JSON example. Secret variable values are never exported.

### Sync with OpenAPI

A collection imported from OpenAPI remembers its source (URL or file name) and, on each request, the operation it comes from. Right-click the collection › **Sync with OpenAPI…** fetches the document again (or lets you pick its new version as a file) and shows the differences before applying anything:

- **new operations** are added, in the folder of their tag;
- **changed operations** get the method, URL, parameters, headers and body example of the document, but keep what you own: filled-in values, headers and parameters you added, auth, scripts, tests, assertions, variables, settings — and the body and documentation if you edited them;
- **operations removed from the document** are listed unchecked: check the ones to delete, the others are kept.

Requests imported before this feature are matched by method and URL.

## Documentation

Right-click a collection › **Generate documentation** shows a readable documentation of the collection: folders as sections, and for each request its method, URL, Markdown documentation, query parameters, headers, body example and authentication. It can be downloaded as **Markdown**, as a standalone **HTML** page (a single file, follows the light or dark theme of the reader) or as **OpenAPI** (JSON or YAML). Secret variables only appear by name.

## Permissions

Collections follow the connection [permissions](/dblumi/features/permissions/):

| Level | Allows |
|---|---|
| Read | view the collection and send GET, HEAD and OPTIONS requests |
| Write | edit requests, folders and environments, and send anything |
| Manage | collection settings, sharing, deletion |

Creating a collection requires the right to create connections.
