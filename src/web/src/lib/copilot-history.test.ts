import { describe, expect, it } from 'vitest'
import { ageGroup, fromStored, groupByAge, requestMessages, type StoredMessage } from './copilot-history'
import type { CopilotMessage } from '@/stores/copilot.store'

const conversation: CopilotMessage[] = [
  { role: 'user', content: 'q1', files: [{ name: 'old.csv', size: 3 }] },
  { role: 'assistant', content: 'a1' },
  { role: 'user', content: 'q2', files: [{ name: 'new.csv', size: 4, type: 'text/csv', data: 'YWJj' }] },
]

describe('requestMessages', () => {
  it('sends the whole conversation when it is not saved yet', () => {
    const sent = requestMessages(conversation, null)
    expect(sent).toHaveLength(3)
    // A file no longer in memory is named in its message.
    expect(sent[0]).toEqual({ role: 'user', content: 'q1\n\n[old.csv]' })
  })

  it('sends only the new question of a saved conversation, with its files', () => {
    expect(requestMessages(conversation, 'c1')).toEqual([
      { role: 'user', content: 'q2', attachments: [{ name: 'new.csv', type: 'text/csv', data: 'YWJj', size: 4 }] },
    ])
  })

  it('sends nothing to regenerate a saved answer', () => {
    expect(requestMessages(conversation.slice(0, 2), 'c1', true)).toEqual([])
    expect(requestMessages(conversation.slice(0, 2), null, true)).toHaveLength(2)
  })
})

describe('fromStored', () => {
  const stored = (m: Partial<StoredMessage>): StoredMessage => ({
    id: 'm', role: 'assistant', content: '', files: [], error: null, createdAt: '2025-01-01T00:00:00Z', ...m,
  })

  it('shows failed answers as errors and keeps file names', () => {
    expect(fromStored([
      stored({ role: 'user', content: 'q', files: [{ name: 'a.pdf', size: 10 }] }),
      stored({ error: 'quota' }),
      stored({ content: 'partial', error: 'cut' }),
      stored({ content: 'ok' }),
    ])).toEqual([
      { role: 'user', content: 'q', files: [{ name: 'a.pdf', size: 10 }] },
      { role: 'assistant', content: '**Error:** quota' },
      { role: 'assistant', content: 'partial\n\n**Error:** cut' },
      { role: 'assistant', content: 'ok' },
    ])
  })
})

describe('groupByAge', () => {
  const now = new Date(2025, 5, 15, 10, 0)
  const at = (days: number, hour = 9) => new Date(2025, 5, 15 - days, hour).toISOString()

  it('sorts by calendar day, not by elapsed hours', () => {
    expect(ageGroup(at(0, 0), now)).toBe('today')
    expect(ageGroup(at(1, 23), now)).toBe('yesterday')
    expect(ageGroup(at(6), now)).toBe('week')
    expect(ageGroup(at(7), now)).toBe('month')
    expect(ageGroup(at(30), now)).toBe('older')
  })

  it('keeps the order and leaves empty groups out', () => {
    const items = [at(0), at(0, 8), at(40)].map((updatedAt, i) => ({ id: String(i), updatedAt }))
    expect(groupByAge(items, now).map((g) => [g.group, g.items.map((i) => i.id)])).toEqual([
      ['today', ['0', '1']],
      ['older', ['2']],
    ])
  })
})
