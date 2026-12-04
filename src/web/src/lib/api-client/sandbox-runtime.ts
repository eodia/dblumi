// The code run inside the script sandbox (an iframe), kept as plain JavaScript source so that it can be
// injected in the iframe's document — and evaluated directly by the unit tests.
//
// It defines `__dblumiSandbox(payload, userFn, rpc?)`: `payload` = { req, res?, vars, envVars, iteration? }, `userFn` =
// `async function (bru, req, res, test, expect, console, pm, dblumi) { …user code… }`, `rpc(method, args)` =
// a call answered by the app (`dblumi.db`). It resolves to
// { req, runtimeVars, envVars, tests, logs, error? } (structured-clone safe).

export const SANDBOX_RUNTIME = String.raw`
function __dblumiSandbox(payload, userFn, rpc) {
  var hasOwn = function (o, k) { return Object.prototype.hasOwnProperty.call(o, k) };
  var logs = [];
  var tests = [];
  var runtimeVars = {};
  var vars = Object.assign({}, payload.vars || {});
  var envVars = Object.assign({}, payload.envVars || {});

  function toStr(v) {
    if (v === undefined || v === null) return '';
    if (typeof v === 'string') return v;
    if (typeof v === 'object') { try { return JSON.stringify(v) } catch (e) { return String(v) } }
    return String(v);
  }
  function fmt(x) {
    if (x === undefined) return 'undefined';
    if (typeof x === 'string') return JSON.stringify(x);
    if (typeof x === 'number' || typeof x === 'boolean' || x === null) return String(x);
    if (x instanceof RegExp) return String(x);
    try { var s = JSON.stringify(x); if (s === undefined) return String(x); return s.length > 200 ? s.slice(0, 200) + '…' : s } catch (e) { return String(x) }
  }
  function show(x) {
    if (typeof x === 'string') return x;
    if (x instanceof Error) return x.name + ': ' + x.message;
    if (x === undefined) return 'undefined';
    try { var s = JSON.stringify(x, null, 2); return s === undefined ? String(x) : s } catch (e) { return String(x) }
  }
  function deepEqual(a, b) {
    if (Object.is(a, b)) return true;
    if (typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) return false;
    if (Array.isArray(a) !== Array.isArray(b)) return false;
    if (a instanceof Date && b instanceof Date) return a.getTime() === b.getTime();
    var ka = Object.keys(a), kb = Object.keys(b);
    if (ka.length !== kb.length) return false;
    for (var i = 0; i < ka.length; i++) { if (!hasOwn(b, ka[i]) || !deepEqual(a[ka[i]], b[ka[i]])) return false }
    return true;
  }
  function typeOf(x) {
    if (x === null) return 'null';
    if (Array.isArray(x)) return 'array';
    if (x instanceof RegExp) return 'regexp';
    if (x instanceof Date) return 'date';
    if (x instanceof Error) return 'error';
    if (typeof Promise !== 'undefined' && x instanceof Promise) return 'promise';
    return typeof x;
  }
  function sizeOf(x) {
    if (typeof x === 'string' || Array.isArray(x)) return x.length;
    if (x instanceof Map || x instanceof Set) return x.size;
    if (x && typeof x === 'object') return Object.keys(x).length;
    return undefined;
  }
  function assertionError(msg) { var e = new Error(msg); e.name = 'AssertionError'; return e }

  function expect(actual, label) {
    var negate = false, deep = false;
    var prefix = label ? String(label) + ': ' : '';
    var a = {};
    function check(ok, msg, negMsg) {
      if (negate ? ok : !ok) throw assertionError(prefix + (negate ? negMsg : msg));
      return a;
    }
    function getter(name, fn) { Object.defineProperty(a, name, { get: fn, enumerable: false }) }
    ['to', 'be', 'been', 'is', 'that', 'which', 'and', 'has', 'have', 'with', 'at', 'of', 'same', 'does', 'but', 'also', 'still', 'own', 'nested', 'any', 'all']
      .forEach(function (w) { getter(w, function () { return a }) });
    getter('not', function () { negate = !negate; return a });
    getter('deep', function () { deep = true; return a });
    var E = 'expected ' + fmt(actual);
    getter('ok', function () { return check(!!actual, E + ' to be truthy', E + ' to be falsy') });
    getter('true', function () { return check(actual === true, E + ' to be true', E + ' to not be true') });
    getter('false', function () { return check(actual === false, E + ' to be false', E + ' to not be false') });
    getter('null', function () { return check(actual === null, E + ' to be null', E + ' to not be null') });
    getter('undefined', function () { return check(actual === undefined, E + ' to be undefined', E + ' to not be undefined') });
    getter('NaN', function () { return check(typeof actual === 'number' && isNaN(actual), E + ' to be NaN', E + ' to not be NaN') });
    getter('exist', function () { return check(actual !== null && actual !== undefined, E + ' to exist', E + ' to not exist') });
    getter('empty', function () {
      var n = sizeOf(actual);
      return check(n === 0, E + ' to be empty', E + ' to not be empty');
    });
    a.equal = a.equals = a.eq = function (v) {
      var ok = deep ? deepEqual(actual, v) : actual === v;
      return check(ok, E + ' to equal ' + fmt(v), E + ' to not equal ' + fmt(v));
    };
    a.eql = a.eqls = function (v) { return check(deepEqual(actual, v), E + ' to deeply equal ' + fmt(v), E + ' to not deeply equal ' + fmt(v)) };
    a.a = a.an = function (type) {
      var t = String(type).toLowerCase();
      return check(typeOf(actual) === t, E + ' to be a ' + t, E + ' to not be a ' + t);
    };
    a.instanceOf = a.instanceof = function (C) { return check(actual instanceof C, E + ' to be an instance of ' + (C && C.name), E + ' to not be an instance of ' + (C && C.name)) };
    a.include = a.includes = a.contain = a.contains = function (v) {
      var ok = false;
      if (typeof actual === 'string') ok = actual.indexOf(String(v)) >= 0;
      else if (Array.isArray(actual)) ok = actual.some(function (x) { return deep || (typeof v === 'object' && v !== null) ? deepEqual(x, v) : x === v });
      else if (actual instanceof Set || actual instanceof Map) ok = actual.has(v);
      else if (actual && typeof actual === 'object') {
        if (v && typeof v === 'object') ok = Object.keys(v).every(function (k) { return hasOwn(actual, k) && deepEqual(actual[k], v[k]) });
        else ok = hasOwn(actual, String(v));
      }
      return check(ok, E + ' to include ' + fmt(v), E + ' to not include ' + fmt(v));
    };
    a.property = function (name, value) {
      var has = actual !== null && actual !== undefined && (name in Object(actual));
      if (arguments.length > 1) {
        return check(has && (deep ? deepEqual(actual[name], value) : actual[name] === value),
          E + ' to have property ' + fmt(name) + ' of ' + fmt(value) + (has ? ', but got ' + fmt(actual[name]) : ''),
          E + ' to not have property ' + fmt(name) + ' of ' + fmt(value));
      }
      check(has, E + ' to have property ' + fmt(name), E + ' to not have property ' + fmt(name));
      return negate ? a : expect(actual[name], label);
    };
    a.length = a.lengthOf = function (n) {
      var size = sizeOf(actual);
      return check(size === n, E + ' to have a length of ' + n + ' but got ' + size, E + ' to not have a length of ' + n);
    };
    a.above = a.gt = a.greaterThan = function (n) { return check(actual > n, E + ' to be above ' + fmt(n), E + ' to be at most ' + fmt(n)) };
    a.least = a.gte = a.greaterThanOrEqual = function (n) { return check(actual >= n, E + ' to be at least ' + fmt(n), E + ' to be below ' + fmt(n)) };
    a.below = a.lt = a.lessThan = function (n) { return check(actual < n, E + ' to be below ' + fmt(n), E + ' to be at least ' + fmt(n)) };
    a.most = a.lte = a.lessThanOrEqual = function (n) { return check(actual <= n, E + ' to be at most ' + fmt(n), E + ' to be above ' + fmt(n)) };
    a.within = function (lo, hi) { return check(actual >= lo && actual <= hi, E + ' to be within ' + lo + '..' + hi, E + ' to not be within ' + lo + '..' + hi) };
    a.match = a.matches = function (re) {
      var r = re instanceof RegExp ? re : new RegExp(String(re));
      return check(r.test(String(actual)), E + ' to match ' + String(r), E + ' not to match ' + String(r));
    };
    a.string = function (s) { return check(typeof actual === 'string' && actual.indexOf(s) >= 0, E + ' to contain ' + fmt(s), E + ' to not contain ' + fmt(s)) };
    a.oneOf = function (list) {
      var ok = Array.isArray(list) && list.some(function (x) { return deep ? deepEqual(x, actual) : x === actual });
      return check(ok, E + ' to be one of ' + fmt(list), E + ' to not be one of ' + fmt(list));
    };
    a.keys = a.key = function () {
      var want = Array.isArray(arguments[0]) ? arguments[0] : Array.prototype.slice.call(arguments);
      var ok = actual !== null && typeof actual === 'object' && want.every(function (k) { return hasOwn(actual, k) });
      return check(ok, E + ' to have keys ' + fmt(want), E + ' to not have keys ' + fmt(want));
    };
    a.satisfy = a.satisfies = function (fn) { return check(!!fn(actual), E + ' to satisfy the predicate', E + ' to not satisfy the predicate') };
    a.members = function (list) {
      var ok = Array.isArray(actual) && Array.isArray(list) && actual.length === list.length &&
        list.every(function (x) { return actual.some(function (y) { return deepEqual(x, y) }) });
      return check(ok, E + ' to have the members ' + fmt(list), E + ' to not have the members ' + fmt(list));
    };
    return a;
  }

  function test(name, fn) {
    var label = String(name);
    var settle = function (p) {
      return p.then(function () { return { name: label, passed: true } },
        function (e) { return { name: label, passed: false, error: e && e.message ? String(e.message) : String(e) } });
    };
    var p;
    try { p = settle(Promise.resolve(fn())) } catch (e) { p = settle(Promise.reject(e)) }
    tests.push(p);
    return p;
  }

  var rq = payload.req || { method: 'GET', url: '', headers: {}, body: undefined };
  rq = { method: String(rq.method || 'GET'), url: String(rq.url || ''), headers: Object.assign({}, rq.headers || {}), body: rq.body };
  function findKey(obj, name) {
    var l = String(name).toLowerCase();
    var keys = Object.keys(obj);
    for (var i = 0; i < keys.length; i++) if (keys[i].toLowerCase() === l) return keys[i];
    return undefined;
  }
  var req = {
    getUrl: function () { return rq.url },
    setUrl: function (u) { rq.url = String(u) },
    getMethod: function () { return rq.method },
    setMethod: function (m) { rq.method = String(m).toUpperCase() },
    getHeader: function (n) { var k = findKey(rq.headers, n); return k === undefined ? undefined : rq.headers[k] },
    getHeaders: function () { return Object.assign({}, rq.headers) },
    setHeader: function (n, v) { var k = findKey(rq.headers, n); if (k !== undefined) delete rq.headers[k]; rq.headers[String(n)] = toStr(v) },
    setHeaders: function (h) { rq.headers = {}; Object.keys(h || {}).forEach(function (k) { rq.headers[k] = toStr(h[k]) }) },
    deleteHeader: function (n) { var k = findKey(rq.headers, n); if (k !== undefined) delete rq.headers[k] },
    getBody: function () { return rq.body },
    setBody: function (b) { rq.body = b }
  };
  Object.defineProperty(req, 'url', { get: function () { return rq.url }, set: function (v) { rq.url = String(v) } });
  Object.defineProperty(req, 'method', { get: function () { return rq.method }, set: function (v) { rq.method = String(v).toUpperCase() } });
  Object.defineProperty(req, 'headers', { get: function () { return rq.headers } });
  Object.defineProperty(req, 'body', { get: function () { return rq.body }, set: function (v) { rq.body = v } });

  var res = undefined;
  if (payload.res) {
    var rs = payload.res;
    var rsHeaders = rs.headers || {};
    res = {
      status: rs.status,
      statusText: rs.statusText,
      headers: rsHeaders,
      body: rs.body,
      bodyBase64: rs.bodyBase64,
      size: rs.size,
      responseTime: rs.responseTime,
      getStatus: function () { return rs.status },
      getStatusText: function () { return rs.statusText },
      getHeader: function (n) { var k = findKey(rsHeaders, n); return k === undefined ? undefined : rsHeaders[k] },
      getHeaders: function () { return rsHeaders },
      getBody: function () { return rs.body },
      getSize: function () { return rs.size },
      getResponseTime: function () { return rs.responseTime }
    };
  }

  var bru = {
    getVar: function (n) { return hasOwn(runtimeVars, n) ? runtimeVars[n] : vars[n] },
    setVar: function (n, v) { runtimeVars[String(n)] = toStr(v) },
    hasVar: function (n) { return hasOwn(runtimeVars, n) || hasOwn(vars, n) },
    getEnvVar: function (n) { return envVars[n] },
    setEnvVar: function (n, v) { envVars[String(n)] = toStr(v) },
    hasEnvVar: function (n) { return hasOwn(envVars, n) },
    interpolate: function (s) {
      return String(s).replace(/\{\{\s*([^{}\s]+)\s*\}\}/g, function (m, n) {
        if (hasOwn(runtimeVars, n)) return runtimeVars[n];
        if (hasOwn(vars, n)) return vars[n];
        if (hasOwn(envVars, n)) return envVars[n];
        return m;
      });
    },
    sleep: function (ms) { return new Promise(function (r) { setTimeout(r, Number(ms) || 0) }) }
  };

  // Postman's pm API, on the same variables: globals, collection variables and variables are the
  // runtime variables (kept for the following requests), the environment is the selected one.
  function pmScope(get, set, has, all) {
    return {
      get: get, set: set, has: has,
      unset: function (n) { set(n, '') },
      clear: function () { Object.keys(all()).forEach(function (k) { set(k, '') }) },
      toObject: function () { return Object.assign({}, all()) },
      replaceIn: bru.interpolate
    };
  }
  var pmRuntime = pmScope(bru.getVar, bru.setVar, bru.hasVar, function () { return Object.assign({}, vars, runtimeVars) });
  function pmHeaders(store, writable) {
    var h = {
      get: function (n) { var k = findKey(store(), n); return k === undefined ? undefined : store()[k] },
      has: function (n) { return findKey(store(), n) !== undefined },
      toObject: function () { return Object.assign({}, store()) },
      each: function (fn) { var s = store(); Object.keys(s).forEach(function (k) { fn({ key: k, value: s[k] }) }) }
    };
    if (writable) {
      h.add = h.upsert = function (x, v) { if (x && typeof x === 'object') req.setHeader(x.key, x.value); else req.setHeader(x, v) };
      h.remove = function (n) { req.deleteHeader(n) };
    }
    return h;
  }
  var pmRequest = { headers: pmHeaders(function () { return rq.headers }, true) };
  Object.defineProperty(pmRequest, 'method', { get: function () { return rq.method }, set: function (v) { req.setMethod(v) } });
  Object.defineProperty(pmRequest, 'url', {
    get: function () { return { toString: function () { return rq.url }, getRaw: function () { return rq.url } } },
    set: function (v) { rq.url = String(v) }
  });
  Object.defineProperty(pmRequest, 'body', {
    get: function () { return { mode: 'raw', raw: typeof rq.body === 'string' ? rq.body : rq.body === undefined ? '' : JSON.stringify(rq.body) } }
  });
  var pmResponse = undefined;
  if (res) {
    var rsr = payload.res;
    var bodyText = function () { return typeof rsr.body === 'string' ? rsr.body : rsr.body == null ? '' : JSON.stringify(rsr.body) };
    var pmTo = { have: {}, be: {} };
    pmTo.have.status = function (c) {
      if (typeof c === 'number') expect(rsr.status, 'status').to.equal(c);
      else expect(rsr.statusText, 'status').to.equal(c);
    };
    pmTo.have.header = function (n, v) {
      var k = findKey(rsr.headers || {}, n);
      if (k === undefined) throw assertionError('expected the response to have the header ' + fmt(n));
      if (arguments.length > 1) expect(rsr.headers[k], n).to.equal(v);
    };
    pmTo.have.body = function (s) { expect(bodyText(), 'body').to.include(s) };
    pmTo.have.jsonBody = function (path) {
      var b = pmResponse.json();
      if (path !== undefined) String(path).split('.').forEach(function (p) {
        if (b === null || typeof b !== 'object' || !hasOwn(b, p)) throw assertionError('expected the JSON body to have ' + fmt(path));
        b = b[p];
      });
    };
    Object.defineProperty(pmTo.be, 'ok', { get: function () { expect(rsr.status >= 200 && rsr.status < 300, 'status ' + rsr.status + ' is 2xx').to.be.true; return pmTo } });
    Object.defineProperty(pmTo.be, 'success', { get: function () { return pmTo.be.ok } });
    pmResponse = {
      code: rsr.status,
      status: rsr.statusText,
      responseTime: rsr.responseTime,
      responseSize: rsr.size,
      headers: pmHeaders(function () { return rsr.headers || {} }, false),
      json: function () { return typeof rsr.body === 'string' ? JSON.parse(rsr.body) : clone(rsr.body) },
      text: bodyText,
      to: pmTo
    };
  }
  var pm = {
    variables: pmRuntime,
    globals: pmRuntime,
    collectionVariables: pmRuntime,
    environment: pmScope(bru.getEnvVar, bru.setEnvVar, bru.hasEnvVar, function () { return envVars }),
    request: pmRequest,
    response: pmResponse,
    test: test,
    expect: expect,
    sendRequest: function () { throw new Error('pm.sendRequest is not available: scripts have no network access') }
  };

  // dblumi's own API (the documented one); bru and pm stay for scripts written for Bruno or Postman.
  var dblumi = {
    vars: pmScope(bru.getVar, bru.setVar, bru.hasVar, function () { return Object.assign({}, vars, runtimeVars) }),
    env: pmScope(bru.getEnvVar, bru.setEnvVar, bru.hasEnvVar, function () { return envVars }),
    request: req,
    response: res,
    test: test,
    expect: expect,
    interpolate: bru.interpolate,
    sleep: bru.sleep
  };
  // The runner's iteration (one per dataset row); a single send is iteration 0 of 1.
  dblumi.iteration = payload.iteration || { index: 0, count: 1, data: {} };
  if (!res) {
    // A pre-request script: say where the code belongs rather than "cannot read properties of undefined".
    var noResponse = function (name) {
      return function () { throw new Error(name + " n'existe qu'apr\u00e8s la r\u00e9ponse : placez ce code dans le script \u00ab Apr\u00e8s la r\u00e9ponse \u00bb (ou dans les Tests).") };
    };
    Object.defineProperty(dblumi, 'response', { get: noResponse('dblumi.response') });
    Object.defineProperty(pm, 'response', { get: noResponse('pm.response') });
  }

  // dblumi.db: the query runs in the app (postMessage RPC, see sandbox.ts), with the user's rights and guardrails.
  dblumi.db = {
    query: function (connection, sql, params, options) {
      if (params && typeof params === 'object' && !Array.isArray(params) && options === undefined) { options = params; params = undefined }
      if (typeof rpc !== 'function') return Promise.reject(new Error("dblumi.db n'est pas disponible ici."));
      if (typeof connection !== 'string' || !connection.trim()) return Promise.reject(new Error('dblumi.db.query : nom ou identifiant de connexion attendu.'));
      if (typeof sql !== 'string' || !sql.trim()) return Promise.reject(new Error('dblumi.db.query : requ\u00eate attendue.'));
      if (params !== undefined && params !== null && !Array.isArray(params)) return Promise.reject(new Error('dblumi.db.query : les param\u00e8tres doivent \u00eatre un tableau ($1, $2\u2026).'));
      var database = options && options.database !== undefined && options.database !== null ? String(options.database) : null;
      return rpc('db.query', { connection: connection, sql: sql, params: params || [], database: database }).then(function (r) {
        if (r && r.truncated) logs.push('[warn] dblumi.db.query : r\u00e9sultat tronqu\u00e9 aux ' + r.rows.length + ' premi\u00e8res lignes.');
        return { rows: r.rows, columns: r.columns, rowCount: r.rowCount, truncated: !!r.truncated };
      });
    },
    one: function (connection, sql, params, options) {
      return dblumi.db.query(connection, sql, params, options).then(function (r) { return r.rows.length > 0 ? r.rows[0] : null });
    }
  };

  function logger(level) {
    return function () {
      var line = Array.prototype.map.call(arguments, show).join(' ');
      logs.push(level ? '[' + level + '] ' + line : line);
    };
  }
  var cons = { log: logger(''), info: logger(''), debug: logger(''), warn: logger('warn'), error: logger('error') };

  function clone(x) {
    if (x === undefined) return undefined;
    try { return JSON.parse(JSON.stringify(x)) } catch (e) { return String(x) }
  }

  var error;
  return Promise.resolve()
    .then(function () { return userFn(bru, req, res, test, expect, cons, pm, dblumi) })
    .catch(function (e) {
      error = e && e.message ? (e.name && e.name !== 'Error' ? e.name + ': ' : '') + String(e.message) : String(e);
    })
    .then(function () { return Promise.all(tests) })
    .then(function (results) {
      var out = {
        req: { method: rq.method, url: rq.url, headers: Object.assign({}, rq.headers), body: clone(rq.body) },
        runtimeVars: runtimeVars,
        envVars: envVars,
        tests: results,
        logs: logs
      };
      if (error !== undefined) out.error = error;
      return out;
    });
}

// The script side of the RPC: send({ id, m, a }) posts a call, settle({ id, ok, v | e }) answers it.
function __dblumiRpcClient(send) {
  var seq = 0, pending = {};
  return {
    call: function (method, args) {
      return new Promise(function (resolve, reject) {
        var id = ++seq;
        pending[id] = { resolve: resolve, reject: reject };
        try { send({ id: id, m: method, a: args }) } catch (e) { delete pending[id]; reject(e) }
      });
    },
    settle: function (r) {
      var p = r && pending[r.id];
      if (!p) return;
      delete pending[r.id];
      if (r.ok) p.resolve(r.v); else p.reject(new Error(String(r.e || 'Erreur')));
    }
  };
}
`

/** The parameters given to the user's code, in order. */
export const SANDBOX_PARAMS = ['bru', 'req', 'res', 'test', 'expect', 'console', 'pm', 'dblumi'] as const
