// Runs the user's pre-request / post-response / test scripts in a hidden sandboxed iframe
// (opaque origin, no network: see SANDBOX_CSP), talking to it through postMessage. Inside the iframe the
// code runs in a Web Worker; on timeout the iframe is removed, which kills the worker (even a `while (true)`).

import { SANDBOX_PARAMS, SANDBOX_RUNTIME } from './sandbox-runtime'
import { runScriptDbQuery, type ScriptDbHandler } from './db'
import { createScriptHost } from './script-host'
import type { ScriptRequest, ScriptResponse, TestResult } from './types'

export type ScriptPhase = 'pre' | 'post' | 'tests'

export type RunScriptOptions = {
  code: string
  phase: ScriptPhase
  req: ScriptRequest
  res?: ScriptResponse | undefined
  /** The variables visible to `bru.getVar` (runtime vars first). */
  vars: Record<string, string>
  envVars: Record<string, string>
  timeoutMs?: number | undefined
  /** Runs the `dblumi.db` queries (default: the query API, as the SQL editor). */
  db?: ScriptDbHandler | undefined
  /** `dblumi.iteration` in the runner. */
  iteration?: ScriptIteration | undefined
}

/** The runner's current iteration: 0-based index, number of iterations and the dataset row. */
export type ScriptIteration = { index: number; count: number; data: Record<string, string> }

export type RunScriptResult = {
  /** The request, possibly changed by a pre-request script. */
  req: ScriptRequest
  /** Only the variables set by the script with `bru.setVar` — merge them into the runtime variables. */
  runtimeVars: Record<string, string>
  /** All the environment variables, with the changes of `bru.setEnvVar`. */
  envVars: Record<string, string>
  tests: TestResult[]
  logs: string[]
  error?: string
}

export const DEFAULT_SCRIPT_TIMEOUT_MS = 5000

function safeJson(x: unknown): string {
  return JSON.stringify(x)
    .replace(/</g, '\\u003c')
    .replace(/\u2028/g, '\\u2028')
    .replace(/\u2029/g, '\\u2029')
}

/** Keeps the user's code from closing the inline `<script>` element. */
function escapeInlineScript(code: string): string {
  return code.replace(/<\/(script)/gi, '<\\/$1').replace(/<!--/g, '<\\!--')
}

/** CSP of the sandbox iframe: inline scripts and blob workers only, no network (`connect-src` falls back to 'none'). */
export const SANDBOX_CSP = "default-src 'none'; script-src 'unsafe-inline' blob:; worker-src blob:"

/**
 * The `srcdoc` of the sandbox iframe (exported for the tests). Three inline scripts:
 * 1. the runtime and the plumbing; 2. the user's function, only compiled (a syntax error is caught here);
 * 3. the boot: the user's code runs in a dedicated Web Worker (built from a Blob URL), so that an infinite
 *    loop does not block the page and dies with the iframe. Without workers, it runs in the iframe itself.
 */
export function buildSandboxDocument(
  opts: Pick<RunScriptOptions, 'code' | 'req' | 'res' | 'vars' | 'envVars' | 'iteration'>,
  nonce: string,
): string {
  const payload = { req: opts.req, res: opts.res ?? null, vars: opts.vars, envVars: opts.envVars, iteration: opts.iteration ?? null }
  const userFn = `async function (${SANDBOX_PARAMS.join(', ')}) {\n${opts.code}\n}`
  const workerSource = `${SANDBOX_RUNTIME}
var __payload = ${JSON.stringify(payload)};
postMessage({ t: 'ready' });
var __userFn = ${userFn};
function __send(m) {
  try { postMessage(m) } catch (e) { postMessage({ t: 'fail', m: String(e && e.message || e) }) }
}
var __rpc = __dblumiRpcClient(function (c) { postMessage({ t: 'rpc', r: c }) });
if (typeof addEventListener === 'function') addEventListener('message', function (ev) { var d = ev.data || {}; if (d.t === 'rpc') __rpc.settle(d.r) });
__dblumiSandbox(__payload, __userFn, __rpc.call).then(
  function (r) { __send({ t: 'done', r: r }) },
  function (e) { __send({ t: 'fail', m: String(e && e.message || e) }) }
);`
  const plumbing = `${SANDBOX_RUNTIME}
var __payload = ${safeJson(payload)};
var __nonce = ${safeJson(nonce)};
var __workerSource = ${safeJson(workerSource)};
var __done = false;
var __worker = null;
var __compileError = null;
var __userFn = null;
function __post(r) {
  if (__done) return;
  __done = true;
  if (__worker) { try { __worker.terminate() } catch (e) {} }
  r.nonce = __nonce;
  try { parent.postMessage(r, '*') } catch (e) { parent.postMessage({ nonce: __nonce, error: String(e && e.message || e) }, '*') }
}
function __fail(msg) {
  __post({ req: __payload.req, runtimeVars: {}, envVars: __payload.envVars, tests: [], logs: [], error: String(msg || 'Erreur de script') });
}
window.addEventListener('error', function (ev) {
  var msg = ev && ev.message;
  if (__userFn === null && __compileError === null) __compileError = msg || 'Erreur de syntaxe';
  else if (!__worker) __fail(msg);
});
// dblumi.db calls go up to the app (parent), their answers come back down (to the worker, if any).
function __rpcOut(c) {
  if (__done) throw new Error('Script termin\u00e9');
  parent.postMessage({ nonce: __nonce, rpc: c }, '*');
}
var __rpcInline = __dblumiRpcClient(__rpcOut);
window.addEventListener('message', function (ev) {
  var d = ev && ev.data;
  if (!d || ev.source !== parent || d.nonce !== __nonce || !d.rpcResult) return;
  if (__worker) __worker.postMessage({ t: 'rpc', r: d.rpcResult }); else __rpcInline.settle(d.rpcResult);
});
function __runInline() {
  __worker = null;
  __dblumiSandbox(__payload, __userFn, __rpcInline.call).then(__post, function (e) { __fail(e && e.message || e) });
}
function __runInWorker() {
  var url = URL.createObjectURL(new Blob([__workerSource], { type: 'text/javascript' }));
  var ready = false;
  __worker = new Worker(url);
  __worker.onmessage = function (ev) {
    var m = ev.data || {};
    if (m.t === 'ready') { ready = true; try { URL.revokeObjectURL(url) } catch (e) {} }
    else if (m.t === 'done') __post(m.r || {});
    else if (m.t === 'fail') __fail(m.m);
    else if (m.t === 'rpc') {
      try { __rpcOut(m.r) } catch (e) { __worker.postMessage({ t: 'rpc', r: { id: m.r && m.r.id, ok: false, e: String(e && e.message || e) } }) }
    }
  };
  __worker.onerror = function (ev) {
    if (ev && ev.preventDefault) ev.preventDefault();
    if (!ready) {
      try { __worker.terminate() } catch (e) {}
      __runInline();
    } else __fail(ev && ev.message);
  };
}
function __boot() {
  if (__compileError !== null || typeof __userFn !== 'function') return __fail(__compileError);
  if (typeof Worker === 'function' && typeof Blob === 'function' && typeof URL !== 'undefined' && URL.createObjectURL) {
    try { return __runInWorker() } catch (e) { __worker = null }
  }
  __runInline();
}`
  const user = `__userFn = ${escapeInlineScript(userFn)};`
  return (
    '<!doctype html><html><head><meta charset="utf-8">' +
    `<meta http-equiv="Content-Security-Policy" content="${SANDBOX_CSP}">` +
    `</head><body><script>${escapeInlineScript(plumbing)}</script><script>${user}</script>` +
    '<script>__boot();</script></body></html>'
  )
}

function randomNonce(): string {
  const bytes = new Uint8Array(16)
  globalThis.crypto.getRandomValues(bytes)
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('')
}

function stringMap(x: unknown, fallback: Record<string, string>): Record<string, string> {
  if (!x || typeof x !== 'object' || Array.isArray(x)) return fallback
  const out: Record<string, string> = {}
  for (const [k, v] of Object.entries(x as Record<string, unknown>)) {
    if (typeof v === 'string') out[k] = v
    else if (v !== undefined && v !== null) out[k] = String(v)
  }
  return out
}

/** The iframe is not trusted: its answer is coerced to the expected shape. */
export function sanitizeResult(data: Record<string, unknown>, opts: Pick<RunScriptOptions, 'req' | 'envVars'>): RunScriptResult {
  const r = data.req && typeof data.req === 'object' ? (data.req as Record<string, unknown>) : null
  const req: ScriptRequest = r
    ? {
        method: typeof r.method === 'string' ? r.method : opts.req.method,
        url: typeof r.url === 'string' ? r.url : opts.req.url,
        headers: stringMap(r.headers, opts.req.headers),
        body: r.body,
      }
    : opts.req
  const tests: TestResult[] = Array.isArray(data.tests)
    ? data.tests
        .filter((t): t is Record<string, unknown> => !!t && typeof t === 'object')
        .map((t) => {
          const result: TestResult = { name: String(t.name ?? ''), passed: t.passed === true }
          if (typeof t.error === 'string') result.error = t.error
          return result
        })
    : []
  const out: RunScriptResult = {
    req,
    runtimeVars: stringMap(data.runtimeVars, {}),
    envVars: stringMap(data.envVars, { ...opts.envVars }),
    tests,
    logs: Array.isArray(data.logs) ? data.logs.map((l) => String(l)) : [],
  }
  if (typeof data.error === 'string') out.error = data.error
  return out
}

export function runScript(opts: RunScriptOptions): Promise<RunScriptResult> {
  const unchanged = (error?: string): RunScriptResult => {
    const r: RunScriptResult = { req: opts.req, runtimeVars: {}, envVars: { ...opts.envVars }, tests: [], logs: [] }
    if (error !== undefined) r.error = error
    return r
  }
  if (!opts.code.trim()) return Promise.resolve(unchanged())
  if (typeof document === 'undefined' || typeof window === 'undefined') {
    return Promise.resolve(unchanged("Les scripts ne peuvent s'exécuter que dans le navigateur."))
  }
  const timeoutMs = opts.timeoutMs && opts.timeoutMs > 0 ? opts.timeoutMs : DEFAULT_SCRIPT_TIMEOUT_MS

  return new Promise((resolve) => {
    const nonce = randomNonce()
    const iframe = document.createElement('iframe')
    iframe.setAttribute('sandbox', 'allow-scripts')
    iframe.setAttribute('aria-hidden', 'true')
    iframe.tabIndex = -1
    iframe.style.cssText = 'position:absolute;width:0;height:0;border:0;visibility:hidden'

    let settled = false
    const finish = (result: RunScriptResult) => {
      if (settled) return
      settled = true
      window.removeEventListener('message', onMessage)
      host.dispose()
      iframe.remove()
      resolve(result)
    }
    const onMessage = (ev: MessageEvent) => {
      if (ev.source !== iframe.contentWindow) return
      const data = ev.data as unknown
      if (!data || typeof data !== 'object' || (data as Record<string, unknown>).nonce !== nonce) return
      if ('rpc' in data) return host.handle((data as Record<string, unknown>).rpc)
      finish(sanitizeResult(data as Record<string, unknown>, opts))
    }
    window.addEventListener('message', onMessage)
    const host = createScriptHost({
      timeoutMs,
      db: opts.db ?? runScriptDbQuery,
      reply: (rpcResult) => iframe.contentWindow?.postMessage({ nonce, rpcResult }, '*'),
      onTimeout: (message) => finish(unchanged(message)),
    })
    iframe.srcdoc = buildSandboxDocument(opts, nonce)
    document.body.appendChild(iframe)
  })
}
