//! `POST {BASE}/run`: a collection (or a folder) run on the server, for CI
//! and the scheduled tasks. Each request is sent like `{BASE}/send`, then its
//! `vars.post` and declarative `asserts` are evaluated (see `expr`); the
//! JavaScript scripts cannot run here and only raise a warning.

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::header,
    response::{IntoResponse, Response},
    Json,
};
use dblumi_base::{auth::AuthUser, time::now_iso, ApiError, AppState};
use serde_json::{json, Map, Value};

use crate::{
    datasets::{self, Dataset},
    expr::{self, AssertResult},
    personal,
    routes::{folder_chain, may_send, open_for, READ_ONLY_SEND},
    send::{self, Context},
    spec::{self, Scope, Secrets},
    store::{self, Folder, Request},
};

type ApiResult<T> = Result<T, ApiError>;

pub const MAX_ITERATIONS: u64 = 1000;
pub const MAX_DELAY_MS: u64 = 10_000;
/// The most sends of one run (iterations × requests).
pub const MAX_SENDS: usize = 50_000;

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(400, message)
}

/// What to run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunOptions {
    pub folder_id: Option<String>,
    pub environment_id: Option<String>,
    pub dataset_id: Option<String>,
    pub iterations: u64,
    pub delay_ms: u64,
    pub stop_on_failure: bool,
    pub request_ids: Option<Vec<String>>,
}

fn opt_id(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

impl RunOptions {
    /// The body of `{BASE}/run` (or a task's options).
    pub fn from_json(v: &Value) -> ApiResult<Self> {
        let iterations = match v.get("iterations") {
            None | Some(Value::Null) => 1,
            Some(n) => match n.as_f64() {
                Some(f) if f.fract() == 0.0 && (1.0..=MAX_ITERATIONS as f64).contains(&f) => f as u64,
                _ => return Err(bad(format!("Le nombre d'itérations doit être compris entre 1 et {MAX_ITERATIONS}."))),
            },
        };
        let delay_ms = match v.get("delayMs") {
            None | Some(Value::Null) => 0,
            Some(n) => match n.as_f64() {
                Some(f) if f >= 0.0 => (f as u64).min(MAX_DELAY_MS),
                _ => return Err(bad("Le délai doit être un nombre positif de millisecondes.")),
            },
        };
        let request_ids = match v.get("requestIds") {
            None | Some(Value::Null) => None,
            Some(Value::Array(a)) => Some(
                a.iter()
                    .map(|x| x.as_str().map(str::to_string).ok_or_else(|| bad("requestIds doit être une liste d'identifiants.")))
                    .collect::<ApiResult<Vec<_>>>()?,
            ),
            Some(_) => return Err(bad("requestIds doit être une liste d'identifiants.")),
        };
        Ok(Self {
            folder_id: opt_id(v, "folderId"),
            environment_id: opt_id(v, "environmentId"),
            dataset_id: opt_id(v, "datasetId"),
            iterations,
            delay_ms,
            stop_on_failure: v.get("stopOnFailure").and_then(Value::as_bool).unwrap_or(false),
            request_ids,
        })
    }
}

fn by_sort<'a>(a_order: i64, a_name: &'a str, b_order: i64, b_name: &'a str) -> std::cmp::Ordering {
    a_order.cmp(&b_order).then_with(|| a_name.to_lowercase().cmp(&b_name.to_lowercase())).then_with(|| a_name.cmp(b_name))
}

/// The requests under `folder_id` (or the whole collection) in run order: a
/// folder's requests first, then its sub-folders, depth-first (the web
/// client's `orderedRequests`).
pub fn ordered_requests<'a>(folders: &[Folder], requests: &'a [Request], folder_id: Option<&str>) -> Vec<&'a Request> {
    fn walk<'a>(folders: &[Folder], requests: &'a [Request], folder_id: Option<&str>, seen: &mut HashSet<String>, out: &mut Vec<&'a Request>) {
        if let Some(f) = folder_id {
            if !seen.insert(f.to_string()) {
                return;
            }
        }
        let mut reqs: Vec<&Request> = requests.iter().filter(|r| r.folder_id.as_deref() == folder_id).collect();
        reqs.sort_by(|a, b| by_sort(a.sort_order, &a.name, b.sort_order, &b.name));
        out.extend(reqs);
        let mut subs: Vec<&Folder> = folders.iter().filter(|f| f.parent_id.as_deref() == folder_id).collect();
        subs.sort_by(|a, b| by_sort(a.sort_order, &a.name, b.sort_order, &b.name));
        for f in subs {
            walk(folders, requests, Some(&f.id), seen, out);
        }
    }
    let mut out = Vec::new();
    walk(folders, requests, folder_id, &mut HashSet::new(), &mut out);
    out
}

fn has_scripts(scope: &Value) -> bool {
    let filled = |v: &Value| v.as_str().is_some_and(|s| !s.trim().is_empty());
    filled(&scope["script"]["pre"]) || filled(&scope["script"]["post"]) || filled(&scope["tests"])
}

pub fn script_warning(name: &str) -> String {
    format!("Scripts JavaScript ignorés côté serveur : {name}")
}

struct Loaded {
    collection: Value,
    folders: Vec<Folder>,
    requests: Vec<Request>,
    environment: Option<store::Environment>,
    dataset: Option<Dataset>,
}

/// What a run needs, 404 when its environment, dataset or folder is unknown.
async fn load(state: &AppState, collection_id: &str, opts: &RunOptions) -> ApiResult<Loaded> {
    let cid = collection_id.to_string();
    let (env_id, dataset_id) = (opts.environment_id.clone(), opts.dataset_id.clone());
    let loaded = state
        .db
        .call(move |c| {
            let environment = match &env_id {
                Some(e) => store::environment(c, &cid, e)?,
                None => None,
            };
            let dataset = match &dataset_id {
                Some(d) => datasets::get(c, &cid, d)?,
                None => None,
            };
            Ok(Loaded {
                collection: store::collection_spec(c, &cid)?,
                folders: store::folders(c, &cid)?,
                requests: store::requests(c, &cid)?,
                environment,
                dataset,
            })
        })
        .await?;
    if opts.environment_id.is_some() && loaded.environment.is_none() {
        return Err(ApiError::new(404, "Environnement introuvable."));
    }
    if opts.dataset_id.is_some() && loaded.dataset.is_none() {
        return Err(ApiError::new(404, "Jeu de données introuvable."));
    }
    if let Some(f) = &opts.folder_id {
        if !loaded.folders.iter().any(|x| &x.id == f) {
            return Err(ApiError::new(404, "Dossier introuvable."));
        }
    }
    Ok(loaded)
}

/// Whether user `user_id` may run the collection with these options (a
/// scheduled task's check): the collection, folder, environment and dataset exist.
pub async fn check(state: &AppState, user_id: &str, collection_id: &str, opts: &RunOptions) -> ApiResult<()> {
    open_for(state, user_id, collection_id).await?;
    load(state, collection_id, opts).await.map(|_| ())
}

/// Runs the collection `collection_id` as user `user_id` (their access
/// applies: a read-only one skips the requests that change something; their
/// personal variable values override the shared ones).
pub async fn run_collection(state: &AppState, user_id: &str, collection_id: &str, opts: &RunOptions) -> ApiResult<Value> {
    let coll = open_for(state, user_id, collection_id).await?;
    let started_at = now_iso();
    let clock = Instant::now();
    let loaded = load(state, collection_id, opts).await?;

    let mut order = ordered_requests(&loaded.folders, &loaded.requests, opts.folder_id.as_deref());
    if let Some(ids) = &opts.request_ids {
        let wanted: HashSet<&str> = ids.iter().map(String::as_str).collect();
        order.retain(|r| wanted.contains(r.id.as_str()));
    }
    let iterations = loaded.dataset.as_ref().map_or(opts.iterations as usize, |d| d.rows.len());
    if iterations.saturating_mul(order.len()) > MAX_SENDS {
        return Err(bad(format!("Exécution trop longue : au plus {MAX_SENDS} envois (itérations × requêtes).")));
    }

    let keys = Secrets { key: &state.config.encryption_key };
    let (uid, cid, env_id) = (user_id.to_string(), collection_id.to_string(), loaded.environment.as_ref().map(|e| e.id.clone()));
    let personal = state.db.call(move |c| personal::overrides(c, &uid, &cid, env_id.as_deref())).await?;
    let mut base_secrets = Vec::new();
    let collection_vars =
        spec::resolve_vars_with(loaded.collection.get("vars").unwrap_or(&Value::Null), &personal.collection, &keys, &mut base_secrets);
    let env_vars = loaded
        .environment
        .as_ref()
        .map(|e| spec::resolve_vars_with(&e.variables, &personal.environment, &keys, &mut base_secrets))
        .unwrap_or_default();
    let collection_scope = spec::scope_spec(&loaded.collection, Scope::Collection, Some(&loaded.collection), &keys);
    let base_url = coll.base_url();

    // What does not change between iterations, per request.
    struct Plan<'a> {
        request: &'a Request,
        spec: Value,
        method: String,
        chain: Vec<Folder>,
        folder_vars: Vec<Vec<(String, String)>>,
        secrets: Vec<String>,
    }
    let mut warnings = Vec::new();
    let plans: Vec<Plan> = order
        .iter()
        .map(|r| {
            let spec = spec::request_spec(&r.spec);
            let chain = folder_chain(&loaded.folders, r.folder_id.as_deref());
            let mut secrets = base_secrets.clone();
            let folder_vars = chain.iter().map(|f| spec::resolve_vars(f.spec.get("vars").unwrap_or(&Value::Null), &keys, &mut secrets)).collect();
            if has_scripts(&spec) || has_scripts(&collection_scope) || chain.iter().any(|f| has_scripts(&f.spec)) {
                warnings.push(script_warning(&r.name));
            }
            let method = spec["method"].as_str().unwrap_or("GET").to_string();
            Plan { request: r, spec, method, chain, folder_vars, secrets }
        })
        .collect();

    let mut runtime: Vec<(String, String)> = Vec::new();
    let set_runtime = |runtime: &mut Vec<(String, String)>, k: &str, v: String| match runtime.iter_mut().find(|(n, _)| n == k) {
        Some(slot) => slot.1 = v,
        None => runtime.push((k.to_string(), v)),
    };
    let mut results = Vec::new();
    let (mut passed, mut failed, mut skipped, mut assert_count, mut asserts_passed) = (0, 0, 0, 0, 0);
    let mut first = true;
    'run: for iteration in 0..iterations {
        let data = loaded.dataset.as_ref().map(|d| d.row_vars(iteration)).unwrap_or_default();
        for plan in &plans {
            if !first && opts.delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(opts.delay_ms)).await;
            }
            first = false;
            let layered: Vec<(String, String)> = runtime.iter().chain(data.iter()).cloned().collect();
            let vars = send::build_vars(base_url.as_deref(), &collection_vars, &plan.folder_vars, &env_vars, &plan.spec["vars"]["pre"], &layered);
            let ctx = Context {
                options: coll.row.options.clone(),
                collection: collection_scope.clone(),
                folders: plan.chain.iter().map(|f| f.spec.clone()).collect(),
                vars,
                secrets: plan.secrets.clone(),
            };
            let prepared = send::prepare(&plan.spec, &ctx);
            let mut entry = Map::new();
            entry.insert("iteration".into(), iteration.into());
            entry.insert("requestId".into(), plan.request.id.clone().into());
            entry.insert("name".into(), plan.request.name.clone().into());
            entry.insert("method".into(), plan.method.clone().into());
            entry.insert("url".into(), prepared.masked_url().into());
            if !may_send(coll.level, &plan.method) {
                entry.insert("durationMs".into(), 0.into());
                entry.insert("asserts".into(), json!([]));
                entry.insert("skipped".into(), READ_ONLY_SEND.into());
                skipped += 1;
                results.push(Value::Object(entry));
                continue;
            }
            let outcome = send::execute(&prepared).await;
            entry.insert("durationMs".into(), outcome.duration_ms.into());
            if let Some(s) = outcome.status {
                entry.insert("status".into(), s.into());
            }
            let mut asserts: Vec<AssertResult> = Vec::new();
            if let Some(e) = &outcome.error {
                entry.insert("error".into(), e.clone().into());
            } else {
                let res = expr::script_response(&outcome.response);
                let mut post = Vec::new();
                for rule in plan.spec["vars"]["post"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                    let name = rule.get("name").and_then(Value::as_str).unwrap_or("").trim();
                    if name.is_empty() || !rule.get("enabled").and_then(Value::as_bool).unwrap_or(true) {
                        continue;
                    }
                    match expr::eval_expr(rule.get("value").and_then(Value::as_str).unwrap_or(""), &res, &ctx.vars) {
                        Ok(v) => post.push((name.to_string(), expr::stringify(&v))),
                        Err(e) => asserts.push(AssertResult { name: format!("vars.post {name}"), passed: false, error: Some(e) }),
                    }
                }
                let mut vars = ctx.vars.clone();
                for (k, v) in post {
                    vars.insert(k.clone(), v.clone());
                    set_runtime(&mut runtime, &k, v);
                }
                asserts.extend(expr::run_asserts(&plan.spec["asserts"], &res, &vars));
            }
            assert_count += asserts.len();
            asserts_passed += asserts.iter().filter(|a| a.passed).count();
            let ok = outcome.error.is_none() && asserts.iter().all(|a| a.passed);
            entry.insert("asserts".into(), asserts.iter().map(AssertResult::to_json).collect::<Vec<_>>().into());
            results.push(Value::Object(entry));
            if ok {
                passed += 1;
            } else {
                failed += 1;
                if opts.stop_on_failure {
                    break 'run;
                }
            }
        }
    }

    Ok(json!({
        "collection": { "id": coll.id(), "name": coll.row.name },
        "startedAt": started_at,
        "durationMs": clock.elapsed().as_millis() as u64,
        "iterations": iterations,
        "summary": {
            "requests": results.len(),
            "passed": passed,
            "failed": failed,
            "skipped": skipped,
            "asserts": assert_count,
            "assertsPassed": asserts_passed,
        },
        "results": results,
        "warnings": warnings,
    }))
}

/// Text fit for an XML attribute or element: escaped, without the
/// characters XML 1.0 forbids.
pub fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
    out
}

fn seconds(ms: u64) -> String {
    format!("{:.3}", ms as f64 / 1000.0)
}

/// A run report as JUnit XML: one `testsuite` per request sent (per
/// iteration when there are several), a `Requête` test case for the send
/// itself then one test case per assertion.
pub fn junit(report: &Value, name: &str) -> String {
    let results = report["results"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let warnings: Vec<&str> = report["warnings"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let several = report["iterations"].as_u64().unwrap_or(1) > 1;
    let timestamp = report["startedAt"].as_str().unwrap_or("");
    let mut suites = String::new();
    let (mut total_tests, mut total_failures, mut total_skipped) = (0, 0, 0);
    for (i, r) in results.iter().enumerate() {
        let req_name = r["name"].as_str().unwrap_or("");
        let method = r["method"].as_str().unwrap_or("");
        let url = r["url"].as_str().unwrap_or("");
        let suite_name = if several { format!("[{}] {req_name}", r["iteration"].as_u64().unwrap_or(0) + 1) } else { req_name.to_string() };
        let classname = xml_escape(&format!("{name}.{req_name}"));
        let ms = r["durationMs"].as_u64().unwrap_or(0);
        let asserts = r["asserts"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let mut cases = String::new();
        let (mut failures, mut skipped) = (0, 0);
        let label = format!("Requête {method} {url}");
        if let Some(reason) = r["skipped"].as_str() {
            skipped += 1;
            cases.push_str(&format!(
                "    <testcase classname=\"{classname}\" name=\"{}\" time=\"0.000\">\n      <skipped message=\"{}\"/>\n    </testcase>\n",
                xml_escape(&label),
                xml_escape(reason)
            ));
        } else if let Some(err) = r["error"].as_str() {
            failures += 1;
            cases.push_str(&format!(
                "    <testcase classname=\"{classname}\" name=\"{}\" time=\"{}\">\n      <failure message=\"{}\" type=\"error\">{}</failure>\n    </testcase>\n",
                xml_escape(&label),
                seconds(ms),
                xml_escape(err),
                xml_escape(err)
            ));
        } else {
            let status = r["status"].as_u64().map(|s| format!(" → {s}")).unwrap_or_default();
            cases.push_str(&format!("    <testcase classname=\"{classname}\" name=\"{}\" time=\"{}\"/>\n", xml_escape(&format!("{label}{status}")), seconds(ms)));
        }
        for a in asserts {
            let a_name = xml_escape(a["name"].as_str().unwrap_or(""));
            if a["passed"].as_bool().unwrap_or(false) {
                cases.push_str(&format!("    <testcase classname=\"{classname}\" name=\"{a_name}\" time=\"0.000\"/>\n"));
            } else {
                failures += 1;
                let err = xml_escape(a["error"].as_str().unwrap_or(""));
                cases.push_str(&format!(
                    "    <testcase classname=\"{classname}\" name=\"{a_name}\" time=\"0.000\">\n      <failure message=\"{err}\" type=\"assert\">{err}</failure>\n    </testcase>\n"
                ));
            }
        }
        let tests = 1 + asserts.len();
        let own_warnings: Vec<&&str> = warnings.iter().filter(|w| **w == script_warning(req_name)).collect();
        let properties = if own_warnings.is_empty() {
            String::new()
        } else {
            let props: String = own_warnings.iter().map(|w| format!("      <property name=\"warning\" value=\"{}\"/>\n", xml_escape(w))).collect();
            format!("    <properties>\n{props}    </properties>\n")
        };
        suites.push_str(&format!(
            "  <testsuite id=\"{i}\" name=\"{}\" tests=\"{tests}\" failures=\"{failures}\" errors=\"0\" skipped=\"{skipped}\" time=\"{}\" timestamp=\"{}\">\n{properties}{cases}  </testsuite>\n",
            xml_escape(&suite_name),
            seconds(ms),
            xml_escape(timestamp)
        ));
        total_tests += tests;
        total_failures += failures;
        total_skipped += skipped;
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"{}\" tests=\"{total_tests}\" failures=\"{total_failures}\" errors=\"0\" skipped=\"{total_skipped}\" time=\"{}\">\n{suites}</testsuites>\n",
        xml_escape(name),
        seconds(report["durationMs"].as_u64().unwrap_or(0))
    )
}

#[derive(serde::Deserialize, Default)]
pub struct RunQuery {
    format: Option<String>,
}

/// `POST {BASE}/run` (`?format=junit` for JUnit XML); the body may be empty.
pub async fn run(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, Query(q): Query<RunQuery>, body: Bytes) -> ApiResult<Response> {
    let body: Value = if body.iter().all(u8::is_ascii_whitespace) {
        json!({})
    } else {
        serde_json::from_slice(&body).map_err(|_| bad("Corps JSON invalide."))?
    };
    let opts = RunOptions::from_json(&body)?;
    let report = run_collection(&state, &user.id, &id, &opts).await?;
    if q.format.as_deref().is_some_and(|f| f.eq_ignore_ascii_case("junit")) {
        let name = report["collection"]["name"].as_str().unwrap_or(&id).to_string();
        let xml = junit(&report, &name);
        return Ok(([(header::CONTENT_TYPE, "application/xml; charset=utf-8")], xml).into_response());
    }
    Ok(Json(report).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(id: &str, parent: Option<&str>, order: i64) -> Folder {
        Folder { id: id.into(), parent_id: parent.map(Into::into), name: id.into(), spec: json!({}), sort_order: order }
    }

    fn request(id: &str, folder: Option<&str>, order: i64) -> Request {
        Request {
            id: id.into(),
            folder_id: folder.map(Into::into),
            name: id.into(),
            method: "GET".into(),
            url: String::new(),
            spec: json!({}),
            sort_order: order,
            updated_at: String::new(),
        }
    }

    #[test]
    fn requests_are_ordered_like_the_client() {
        let folders = [folder("f2", None, 2), folder("f1", None, 1), folder("f1a", Some("f1"), 0)];
        let requests = [
            request("r-f1a", Some("f1a"), 0),
            request("root-b", None, 1),
            request("r-f1", Some("f1"), 5),
            request("root-a", None, 0),
            request("r-f2", Some("f2"), 0),
        ];
        let ids = |f: Option<&str>| ordered_requests(&folders, &requests, f).iter().map(|r| r.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(None), ["root-a", "root-b", "r-f1", "r-f1a", "r-f2"]);
        assert_eq!(ids(Some("f1")), ["r-f1", "r-f1a"]);
    }

    #[test]
    fn options_are_checked() {
        let o = RunOptions::from_json(&json!({ "iterations": 3, "delayMs": 999999, "datasetId": " ", "stopOnFailure": true })).unwrap();
        assert_eq!((o.iterations, o.delay_ms, o.dataset_id, o.stop_on_failure), (3, MAX_DELAY_MS, None, true));
        assert_eq!(RunOptions::from_json(&json!({})).unwrap().iterations, 1);
        assert!(RunOptions::from_json(&json!({ "iterations": 0 })).is_err());
        assert!(RunOptions::from_json(&json!({ "iterations": 1001 })).is_err());
        assert!(RunOptions::from_json(&json!({ "requestIds": "x" })).is_err());
    }

    #[test]
    fn junit_reports_escape_and_count() {
        let report = json!({
            "startedAt": "2025-01-01T00:00:00Z",
            "durationMs": 1500,
            "iterations": 2,
            "results": [
                { "iteration": 0, "requestId": "a", "name": "Login <\"x\">", "method": "POST", "url": "http://h/?a=1&b=2", "status": 200, "durationMs": 20,
                  "asserts": [{ "name": "res.status eq 200", "passed": true }, { "name": "res.body.ok eq true", "passed": false, "error": "attendu true, obtenu 'no'\u{1}" }] },
                { "iteration": 1, "requestId": "b", "name": "Delete", "method": "DELETE", "url": "http://h/", "durationMs": 0, "asserts": [], "skipped": "Lecture seule" },
                { "iteration": 1, "requestId": "c", "name": "Down", "method": "GET", "url": "http://h/", "durationMs": 3, "asserts": [], "error": "connexion refusée" },
            ],
            "warnings": [script_warning("Down")],
        });
        let xml = junit(&report, "Ma & collection");
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"Ma &amp; collection\" tests=\"5\" failures=\"2\" errors=\"0\" skipped=\"1\" time=\"1.500\">"));
        assert!(xml.contains("<testsuite id=\"0\" name=\"[1] Login &lt;&quot;x&quot;&gt;\" tests=\"3\" failures=\"1\""));
        assert!(xml.contains("Requête POST http://h/?a=1&amp;b=2 → 200"));
        assert!(xml.contains("<failure message=\"attendu true, obtenu &apos;no&apos;\" type=\"assert\">"));
        assert!(xml.contains("<skipped message=\"Lecture seule\"/>"));
        assert!(xml.contains("<failure message=\"connexion refusée\" type=\"error\">"));
        assert!(xml.contains("<property name=\"warning\" value=\"Scripts JavaScript ignorés côté serveur : Down\"/>"));
        assert!(!xml.contains('\u{1}'));
        assert_eq!(xml.matches("<testsuite ").count(), 3);
    }
}
