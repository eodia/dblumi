import { readSSE } from '@/api/client'
import type { GuardrailInfo } from '@/stores/editor.store'

export type DdlOutcome =
  | { status: 'done' }
  | { status: 'guardrail'; index: number; guardrail: GuardrailInfo }
  | { status: 'error'; index: number; message: string }

/**
 * Runs DDL statements one by one through the query API, from `start`. Without
 * `force` the guardrails of the connection apply: the run stops on the first
 * statement they hold back, to be confirmed and resumed from there.
 */
export async function runDdl(
  connectionId: string,
  database: string | null,
  statements: string[],
  { start = 0, force = false }: { start?: number; force?: boolean } = {},
): Promise<DdlOutcome> {
  for (let index = start; index < statements.length; index++) {
    const sql = statements[index]!
    // Only the first held-back statement is confirmed: the next ones are checked again.
    const forced = force && index === start
    try {
      for await (const { event, data } of readSSE('/query', { connectionId, database: database ?? undefined, sql, limit: 1, force: forced })) {
        if (event === '__http') {
          const { status, body } = data as { status: number; body: Record<string, unknown> }
          if (status === 422 && body['type'] === 'guardrail') {
            return {
              status: 'guardrail',
              index,
              guardrail: { level: body['level'] as GuardrailInfo['level'], message: String(body['message'] ?? ''), details: String(body['details'] ?? '') },
            }
          }
          return { status: 'error', index, message: String(body['message'] ?? body['title'] ?? 'Request failed') }
        }
        if (event === 'error') {
          const d = data as { message?: string; detail?: string }
          return { status: 'error', index, message: [d.message || 'Query execution failed', d.detail].filter(Boolean).join('\n') }
        }
      }
    } catch (err) {
      return { status: 'error', index, message: err instanceof Error ? err.message : String(err) }
    }
  }
  return { status: 'done' }
}
