import { api, readSSE } from './client'
import type { CopilotMessage } from '@/stores/copilot.store'
import { requestMessages, type ConversationSummary, type StoredMessage } from '@/lib/copilot-history'

export type { CopilotMessage }

export type CopilotContext = {
  tabKind: 'query' | 'table' | 'function'
  tabName: string
  sql: string
}

export type CopilotChunk =
  | { type: 'conversation'; id: string; title: string }
  | { type: 'text'; text: string }
  | { type: 'done' }
  | { type: 'error'; message: string }

export async function* streamCopilot(
  connectionId: string,
  messages: CopilotMessage[],
  options: { context?: CopilotContext | undefined; conversationId?: string | null; regenerate?: boolean; signal?: AbortSignal } = {},
): AsyncGenerator<CopilotChunk> {
  const conversationId = options.conversationId ?? null
  const body = {
    connectionId,
    messages: requestMessages(messages, conversationId, options.regenerate),
    context: options.context,
    ...(conversationId ? { conversationId } : {}),
    ...(conversationId && options.regenerate ? { regenerate: true } : {}),
  }
  for await (const { event, data } of readSSE('/copilot', body, options.signal)) {
    if (event === '__http') {
      const resp = data as { status: number; body: Record<string, unknown> }
      yield { type: 'error', message: (resp.body['message'] ?? resp.body['title'] ?? 'Erreur') as string }
      return
    }
    if (event === 'conversation') {
      const c = data as { id: string; title: string }
      yield { type: 'conversation', id: c.id, title: c.title }
    } else if (event === 'text') {
      yield { type: 'text', text: (data as { text: string }).text }
    } else if (event === 'done') {
      yield { type: 'done' }
    } else if (event === 'error') {
      yield { type: 'error', message: (data as { message: string }).message }
    }
  }
}

export type AssistTarget = {
  connectionId: string
  database?: string | undefined
  sql: string
  locale: string
}

export type QueryFix = { sql: string; explanation: string }

/** One-shot fix of a failing statement: only the SQL, the error and the schema leave the browser. */
export function fixQuery(body: AssistTarget & { error: string }): Promise<QueryFix> {
  return api.post<QueryFix>('/copilot/fix', body)
}

export type ExplainChunk = { type: 'text'; text: string } | { type: 'done' } | { type: 'error'; message: string }

export async function* streamExplain(body: AssistTarget, signal?: AbortSignal): AsyncGenerator<ExplainChunk> {
  for await (const { event, data } of readSSE('/copilot/explain', body, signal)) {
    if (event === '__http') {
      const resp = data as { status: number; body: Record<string, unknown> }
      yield { type: 'error', message: (resp.body['message'] ?? resp.body['title'] ?? 'Erreur') as string }
      return
    }
    if (event === 'text') yield { type: 'text', text: (data as { text: string }).text }
    else if (event === 'done') yield { type: 'done' }
    else if (event === 'error') yield { type: 'error', message: (data as { message: string }).message }
  }
}

export const copilotConversationsApi = {
  list: (params: { q?: string; limit?: number; offset?: number } = {}) => {
    const search = new URLSearchParams()
    if (params.q) search.set('q', params.q)
    if (params.limit != null) search.set('limit', String(params.limit))
    if (params.offset != null) search.set('offset', String(params.offset))
    const qs = search.toString()
    return api.get<{ conversations: ConversationSummary[]; total: number }>(`/copilot/conversations${qs ? `?${qs}` : ''}`)
  },
  get: (id: string) =>
    api.get<{ conversation: ConversationSummary; messages: StoredMessage[] }>(`/copilot/conversations/${id}`),
  rename: (id: string, title: string) =>
    api.patch<{ conversation: ConversationSummary }>(`/copilot/conversations/${id}`, { title }),
  remove: (id: string) => api.del<void>(`/copilot/conversations/${id}`),
  removeAll: () => api.del<{ deleted: number }>('/copilot/conversations'),
}
