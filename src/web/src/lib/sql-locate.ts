export type Located = { from: number; to: number; text: string }

/**
 * Places each split statement back in the document, in order: the splitters
 * return trimmed statements (sometimes without their `;`), so they are found
 * by searching forward from the end of the previous one.
 */
export function locateStatements(doc: string, statements: string[]): Located[] {
  const out: Located[] = []
  let cursor = 0
  for (const raw of statements) {
    const text = raw.trim()
    if (!text) continue
    const from = doc.indexOf(text, cursor)
    if (from < 0) continue
    out.push({ from, to: from + text.length, text })
    cursor = from + text.length
  }
  return out
}

/** Statement containing `pos`, else the closest one before it, else the first one. */
export function statementAt(doc: string, statements: string[], pos: number): Located | null {
  const located = locateStatements(doc, statements)
  if (located.length === 0) return null
  let best: Located | null = null
  for (const s of located) {
    if (s.from <= pos && pos <= s.to) return s
    if (s.to <= pos) best = s
  }
  return best ?? located[0]!
}

/**
 * Range of the document that ran: the executed text if it is found in the
 * document (the nearest occurrence to `hint` when several), the whole document otherwise.
 */
export function locateExecuted(doc: string, executed: string, hint = 0): { from: number; to: number } {
  const text = executed.trim()
  if (!text || doc.trim() === text) return { from: 0, to: doc.length }
  let best = -1
  for (let i = doc.indexOf(text); i >= 0; i = doc.indexOf(text, i + 1)) {
    if (best < 0 || Math.abs(i - hint) < Math.abs(best - hint)) best = i
  }
  return best < 0 ? { from: 0, to: doc.length } : { from: best, to: best + text.length }
}

/** Corrected statement as it should replace `range`: no doubled `;` when the document keeps its own. */
export function fitReplacement(doc: string, range: { from: number; to: number }, sql: string): string {
  const fixed = sql.trim()
  return doc.slice(range.to).trimStart().startsWith(';') ? fixed.replace(/;+\s*$/, '') : fixed
}
