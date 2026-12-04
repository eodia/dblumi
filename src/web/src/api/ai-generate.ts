import { api, readSSE, ApiError } from './client'

export type GeneratedCell = string | number | boolean | null

export type GenerateRequest = {
  connectionId: string
  database?: string | null | undefined
  table: string
  rowCount: number
  instructions?: string
  /** `false`: random values even when the AI is configured. */
  useAi?: boolean
}

export type GenerateResult = {
  table: string
  columns: string[]
  rows: GeneratedCell[][]
  /** The INSERT script of the rows. */
  sql: string
  warnings: string[]
  /** Whether the AI produced the rows (else the random generator). */
  ai: boolean
}

function httpMessage(data: unknown): string {
  const { status, body } = data as { status: number; body: { title?: string; message?: string; error?: { issues?: Array<{ path: unknown[]; message: string }> } } }
  const issue = body?.error?.issues?.[0]
  if (issue) return `${issue.path.join('.')}: ${issue.message}`
  return body?.title ?? body?.message ?? `HTTP ${status}`
}

/** Generates test rows for a table (SSE: progress, done, error). */
export async function generateRows(
  request: GenerateRequest,
  onProgress: (generated: number, total: number) => void,
  signal?: AbortSignal,
): Promise<GenerateResult> {
  for await (const { event, data } of readSSE('/transfer/ai-generate', request, signal)) {
    if (event === '__http') throw new ApiError((data as { status: number }).status, httpMessage(data))
    if (event === 'progress') {
      const p = data as { generated: number; total: number }
      onProgress(p.generated, p.total)
    }
    if (event === 'error') throw new Error((data as { message: string }).message)
    if (event === 'done') return data as GenerateResult
  }
  throw new Error('Generation interrupted')
}

export const insertGenerated = (body: {
  connectionId: string
  database?: string | null | undefined
  table: string
  columns: string[]
  rows: GeneratedCell[][]
}) => api.post<{ inserted: number }>('/transfer/ai-generate/insert', body)
