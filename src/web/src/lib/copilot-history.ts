import type { CopilotFile, CopilotMessage } from '@/stores/copilot.store'

/** A saved conversation as the history lists it. */
export type ConversationSummary = {
  id: string
  title: string
  connectionId: string | null
  connectionName: string | null
  database: string | null
  createdAt: string
  updatedAt: string
}

/** A saved message: an answer that failed keeps its error apart from its words. */
export type StoredMessage = {
  id: string
  role: 'user' | 'assistant'
  content: string
  files: CopilotFile[]
  error: string | null
  createdAt: string
}

/**
 * A message as the API takes it: its files, read again by the server. Those no longer in
 * memory (after a reload) are named in its text.
 */
export function toRequest(m: CopilotMessage) {
  const files = m.files ?? []
  const attachments = files
    .filter((f) => f.data)
    .map((f) => ({ name: f.name, type: f.type || null, data: f.data, ...(f.size != null ? { size: f.size } : {}) }))
  const lost = files.filter((f) => !f.data).map((f) => f.name)
  const content = lost.length ? `${m.content}\n\n[${lost.join(', ')}]`.trim() : m.content
  return { role: m.role, content, ...(attachments.length ? { attachments } : {}) }
}

/**
 * What the panel sends for a turn. A saved conversation is read again by the server: only the
 * new question goes, or nothing when its last answer is asked again. Otherwise the whole
 * conversation goes, and the server saves it.
 */
export function requestMessages(messages: CopilotMessage[], conversationId: string | null, regenerate = false) {
  if (!conversationId) return messages.map(toRequest)
  if (regenerate) return []
  const last = messages[messages.length - 1]
  return last && last.role === 'user' ? [toRequest(last)] : []
}

/** The saved messages as the panel shows them. */
export function fromStored(messages: StoredMessage[]): CopilotMessage[] {
  return messages.map((m) => {
    let content = m.content
    if (m.role === 'assistant' && m.error) {
      content = content ? `${content}\n\n**Error:** ${m.error}` : `**Error:** ${m.error}`
    }
    return { role: m.role, content, ...(m.files.length ? { files: m.files } : {}) }
  })
}

export type AgeGroup = 'today' | 'yesterday' | 'week' | 'month' | 'older'

const startOfDay = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime()

export function ageGroup(iso: string, now = new Date()): AgeGroup {
  const days = Math.round((startOfDay(now) - startOfDay(new Date(iso))) / 86_400_000)
  if (days <= 0) return 'today'
  if (days === 1) return 'yesterday'
  if (days < 7) return 'week'
  if (days < 30) return 'month'
  return 'older'
}

/** The conversations by age, most recent first; the empty groups are left out. */
export function groupByAge<T extends { updatedAt: string }>(items: T[], now = new Date()) {
  const order: AgeGroup[] = ['today', 'yesterday', 'week', 'month', 'older']
  const groups = new Map<AgeGroup, T[]>()
  for (const item of items) {
    const g = ageGroup(item.updatedAt, now)
    groups.set(g, [...(groups.get(g) ?? []), item])
  }
  return order.filter((g) => groups.has(g)).map((g) => ({ group: g, items: groups.get(g)! }))
}

/** "14:32" today, a short date otherwise. */
export function shortDate(iso: string, locale: string, now = new Date()) {
  const d = new Date(iso)
  if (ageGroup(iso, now) === 'today') return d.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' })
  const sameYear = d.getFullYear() === now.getFullYear()
  return d.toLocaleDateString(locale, { day: 'numeric', month: 'short', ...(sameYear ? {} : { year: 'numeric' }) })
}
