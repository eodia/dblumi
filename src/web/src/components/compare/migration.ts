import type { CompareStatement } from '@/api/compare'

/**
 * The statements of a compare result; a response without them (an older
 * server) runs its whole script as one statement, unless it only holds comments.
 */
export function statementsOf(result: { script: string; statements?: CompareStatement[] | undefined }): CompareStatement[] {
  if (Array.isArray(result.statements)) return result.statements
  const meaningful = result.script.split('\n').some((l) => l.trim() !== '' && !l.trim().startsWith('--'))
  return meaningful ? [{ id: 'script', sql: result.script.trim(), kind: 'script', object: '', commented: false, risk: null }] : []
}

/** The statements checked by default: every one that is not commented out. */
export const defaultSelection = (statements: CompareStatement[]) => new Set(statements.filter((s) => !s.commented).map((s) => s.id))

/** `{ kind: count }` in order of first appearance. */
export function countByKind(statements: CompareStatement[]): Array<[string, number]> {
  const counts = new Map<string, number>()
  for (const s of statements) counts.set(s.kind, (counts.get(s.kind) ?? 0) + 1)
  return [...counts]
}

export const hasDanger = (statements: CompareStatement[]) => statements.some((s) => s.risk?.level === 'danger')

const RISK_ORDER = { danger: 0, warning: 1, info: 2 } as const

/** The statements carrying a risk, most severe first (stable within a level). */
export const risky = (statements: CompareStatement[]) =>
  statements
    .map((s, i) => [s, i] as const)
    .filter(([s]) => s.risk)
    .sort(([a, i], [b, j]) => RISK_ORDER[a.risk!.level] - RISK_ORDER[b.risk!.level] || i - j)
    .map(([s]) => s)

const stripSemicolon = (sql: string) => sql.trim().replace(/;\s*$/, '')

/** The statements as a `.sql` script: one per block, ending with `;`, risks as comments above them. */
export function toSqlScript(statements: CompareStatement[], header?: string): string {
  const parts = statements.map((s) => {
    const lines: string[] = []
    if (s.risk) lines.push(`-- [${s.risk.level.toUpperCase()}] ${s.risk.message.replace(/\n/g, ' ')}`)
    const sql = `${stripSemicolon(s.sql)};`
    lines.push(s.commented ? sql.split('\n').map((l) => `-- ${l}`).join('\n') : sql)
    return lines.join('\n')
  })
  return `${header ? `${header.split('\n').map((l) => `-- ${l}`).join('\n')}\n\n` : ''}${parts.join('\n\n')}\n`
}

/** A file name for the export: `migration-<target>-<yyyymmdd-hhmm>.sql`. */
export function sqlFileName(target: string, now = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, '0')
  const stamp = `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}`
  const name = target.replace(/[^\w.-]+/g, '_').replace(/^_+|_+$/g, '') || 'target'
  return `migration-${name}-${stamp}.sql`
}

/** Starts the download of a text file. */
export function downloadText(name: string, text: string) {
  const url = URL.createObjectURL(new Blob([text], { type: 'application/sql;charset=utf-8' }))
  const a = document.createElement('a')
  a.href = url
  a.download = name
  a.click()
  setTimeout(() => URL.revokeObjectURL(url), 1000)
}
