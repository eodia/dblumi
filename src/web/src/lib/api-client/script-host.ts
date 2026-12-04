// The app side of a script run: answers the `dblumi.db` calls of the sandbox and keeps its clock.
// The script's own time counts against its timeout; while a DB call is pending the clock is paused and the
// time counts against a separate DB budget (SCRIPT_DB_TIMEOUT_MS for the whole run), so a slow query does
// not kill the script, but nothing runs forever.

import type { ScriptDbHandler, ScriptDbQuery } from './db'

export const SCRIPT_DB_TIMEOUT_MS = 30_000
export const SCRIPT_DB_MAX_CALLS = 100

export type RpcAnswer = { id: number; ok: true; v: unknown } | { id: number; ok: false; e: string }

export type ScriptHostOptions = {
  timeoutMs: number
  dbTimeoutMs?: number | undefined
  db?: ScriptDbHandler | undefined
  /** Sends an answer down to the sandbox. */
  reply: (answer: RpcAnswer) => void
  /** The run is over its time: kill the sandbox with this message. */
  onTimeout: (message: string) => void
}

export type ScriptHost = {
  /** A call posted by the sandbox (untrusted). */
  handle: (call: unknown) => void
  /** The sandbox is gone: stops the clock and aborts the pending calls. */
  dispose: () => void
}

function errorText(e: unknown): string {
  return e instanceof Error ? e.message : String(e)
}

/** The arguments of a `db.query` call, coerced: they come from the user's code. */
function dbQueryOf(a: unknown): ScriptDbQuery {
  const x = a && typeof a === 'object' ? (a as Record<string, unknown>) : {}
  if (typeof x.connection !== 'string' || typeof x.sql !== 'string') throw new Error('dblumi.db.query : connexion et requête attendues.')
  return {
    connection: x.connection,
    sql: x.sql,
    params: Array.isArray(x.params) ? x.params : [],
    database: typeof x.database === 'string' && x.database ? x.database : null,
  }
}

export function createScriptHost(opts: ScriptHostOptions): ScriptHost {
  const dbTotal = opts.dbTimeoutMs ?? SCRIPT_DB_TIMEOUT_MS
  let scriptLeft = opts.timeoutMs
  let dbLeft = dbTotal
  let pending = 0
  let calls = 0
  let since = Date.now()
  let disposed = false
  let timer: ReturnType<typeof setTimeout> | undefined
  const controllers = new Set<AbortController>()

  const consume = () => {
    const now = Date.now()
    if (pending > 0) dbLeft -= now - since
    else scriptLeft -= now - since
    since = now
  }
  const arm = () => {
    clearTimeout(timer)
    timer = pending > 0
      ? setTimeout(() => opts.onTimeout(`Délai dépassé : les requêtes dblumi.db ont pris plus de ${Math.round(dbTotal / 1000)} s, le script a été interrompu.`), Math.max(0, dbLeft))
      : setTimeout(() => opts.onTimeout(`Délai dépassé (${opts.timeoutMs} ms) : le script a été interrompu.`), Math.max(0, scriptLeft))
  }
  arm()

  return {
    handle(call) {
      if (disposed || !call || typeof call !== 'object') return
      const { id, m, a } = call as { id?: unknown; m?: unknown; a?: unknown }
      if (typeof id !== 'number') return
      const fail = (e: string) => opts.reply({ id, ok: false, e })
      if (m !== 'db.query') return fail(`Appel inconnu : ${String(m)}`)
      if (!opts.db) return fail("dblumi.db n'est pas disponible ici.")
      if (++calls > SCRIPT_DB_MAX_CALLS) return fail(`Trop de requêtes dblumi.db (${SCRIPT_DB_MAX_CALLS} au plus par script).`)
      let query: ScriptDbQuery
      try { query = dbQueryOf(a) } catch (e) { return fail(errorText(e)) }

      consume()
      pending++
      arm()
      const controller = new AbortController()
      controllers.add(controller)
      opts.db(query, controller.signal)
        .then((v): RpcAnswer => ({ id, ok: true, v }), (e: unknown): RpcAnswer => ({ id, ok: false, e: errorText(e) }))
        .then((answer) => {
          controllers.delete(controller)
          if (disposed) return
          consume()
          pending--
          arm()
          opts.reply(answer)
        })
    },
    dispose() {
      disposed = true
      clearTimeout(timer)
      controllers.forEach((c) => c.abort())
      controllers.clear()
    },
  }
}
