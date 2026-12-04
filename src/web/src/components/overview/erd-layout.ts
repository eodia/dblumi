/**
 * Layout and image export of the ERD. Pure: positions in, positions or SVG
 * text out (no dependency on the graph library nor on the DOM).
 */

export type Box = { id: string; height: number }
export type Link = { from: string; to: string }
export type Point = { x: number; y: number }

export const NODE_W = 260
export const HEADER_H = 36
export const COL_H = 24

const COL_GAP = 120
const ROW_GAP = 40

/**
 * Layered layout: a table is placed one column to the right of the tables it
 * references (`from` → `to` is a foreign key of `from`), so the referenced
 * tables come first, left to right. Inside a layer, tables follow the average
 * position of their parents to limit crossings; a long layer wraps into
 * several columns.
 */
export function autoLayout(boxes: Box[], links: Link[]): Record<string, Point> {
  const ids = new Set(boxes.map((b) => b.id))
  const parents = new Map<string, string[]>()
  for (const l of links) {
    if (!ids.has(l.from) || !ids.has(l.to) || l.from === l.to) continue
    const list = parents.get(l.from) ?? []
    if (!list.includes(l.to)) list.push(l.to)
    parents.set(l.from, list)
  }

  const rank = new Map<string, number>()
  const visiting = new Set<string>()
  const rankOf = (id: string): number => {
    const known = rank.get(id)
    if (known !== undefined) return known
    if (visiting.has(id)) return 0 // cycle: break it here
    visiting.add(id)
    const ps = parents.get(id) ?? []
    const r = ps.length === 0 ? 0 : 1 + Math.max(...ps.map(rankOf))
    visiting.delete(id)
    rank.set(id, r)
    return r
  }
  for (const b of boxes) rankOf(b.id)

  const layers: Box[][] = []
  for (const b of [...boxes].sort((a, z) => a.id.localeCompare(z.id))) {
    const r = rank.get(b.id) ?? 0
    ;(layers[r] ??= []).push(b)
  }

  const perColumn = Math.max(4, Math.ceil(Math.sqrt(boxes.length)))
  const order = new Map<string, number>()
  const out: Record<string, Point> = {}
  let column = 0
  for (const layer of layers) {
    if (!layer || layer.length === 0) continue
    const score = (b: Box) => {
      const ps = (parents.get(b.id) ?? []).map((p) => order.get(p)).filter((n): n is number => n !== undefined)
      return ps.length ? ps.reduce((s, n) => s + n, 0) / ps.length : Number.MAX_SAFE_INTEGER
    }
    const sorted = layer.map((b, i) => ({ b, s: score(b), i })).sort((a, z) => a.s - z.s || a.i - z.i).map((x) => x.b)
    for (let start = 0; start < sorted.length; start += perColumn) {
      let y = 0
      sorted.slice(start, start + perColumn).forEach((b, i) => {
        out[b.id] = { x: column * (NODE_W + COL_GAP), y }
        order.set(b.id, start + i)
        y += b.height + ROW_GAP
      })
      column++
    }
  }
  return out
}

// ── SVG export ───────────────────────────────────

export type SvgTable = {
  id: string
  name: string
  x: number
  y: number
  columns: Array<{ name: string; type: string; pk: boolean; fk: boolean }>
  /** Columns left out (collapsed node). */
  more: number
}

export type SvgColors = {
  background: string
  card: string
  header: string
  border: string
  text: string
  muted: string
  pk: string
  fk: string
  edge: string
}

const esc = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;')

const clip = (s: string, max: number) => (s.length > max ? `${s.slice(0, max - 1)}…` : s)

export function tableHeight(t: Pick<SvgTable, 'columns' | 'more'>): number {
  return HEADER_H + t.columns.length * COL_H + (t.more > 0 ? COL_H : 0) + 8
}

/** Standalone SVG of the diagram (no external resources: safe to draw on a canvas for PNG). */
export function erdToSvg(tables: SvgTable[], links: Array<Link & { label?: string }>, colors: SvgColors): { svg: string; width: number; height: number } {
  const PAD = 24
  if (tables.length === 0) return { svg: '<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>', width: 1, height: 1 }
  const minX = Math.min(...tables.map((t) => t.x)) - PAD
  const minY = Math.min(...tables.map((t) => t.y)) - PAD
  const maxX = Math.max(...tables.map((t) => t.x + NODE_W)) + PAD
  const maxY = Math.max(...tables.map((t) => t.y + tableHeight(t))) + PAD
  const width = Math.ceil(maxX - minX)
  const height = Math.ceil(maxY - minY)
  const byId = new Map(tables.map((t) => [t.id, t]))
  const font = 'font-family="ui-sans-serif, system-ui, sans-serif"'
  const mono = 'font-family="ui-monospace, SFMono-Regular, Menlo, monospace"'

  const parts: string[] = [
    `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="${minX} ${minY} ${width} ${height}">`,
    `<defs><marker id="arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="8" markerHeight="8" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="${colors.edge}"/></marker></defs>`,
    `<rect x="${minX}" y="${minY}" width="${width}" height="${height}" fill="${colors.background}"/>`,
  ]

  for (const l of links) {
    const a = byId.get(l.from)
    const b = byId.get(l.to)
    if (!a || !b) continue
    const ay = a.y + HEADER_H / 2
    const by = b.y + HEADER_H / 2
    const rightward = b.x >= a.x + NODE_W / 2
    const ax = rightward ? a.x + NODE_W : a.x
    const bx = rightward ? b.x : b.x + NODE_W
    const dx = Math.max(40, Math.abs(bx - ax) / 2) * (rightward ? 1 : -1)
    parts.push(`<path d="M${ax},${ay} C${ax + dx},${ay} ${bx - dx},${by} ${bx},${by}" fill="none" stroke="${colors.edge}" stroke-width="1.5" marker-end="url(#arrow)"/>`)
    if (l.label) {
      parts.push(`<text x="${(ax + bx) / 2}" y="${(ay + by) / 2 - 4}" font-size="9" text-anchor="middle" fill="${colors.muted}" ${mono}>${esc(l.label)}</text>`)
    }
  }

  for (const t of tables) {
    const h = tableHeight(t)
    parts.push(`<g transform="translate(${t.x},${t.y})">`)
    parts.push(`<rect width="${NODE_W}" height="${h}" rx="4" fill="${colors.card}" stroke="${colors.border}"/>`)
    parts.push(`<path d="M0,4 a4,4 0 0 1 4,-4 h${NODE_W - 8} a4,4 0 0 1 4,4 v${HEADER_H - 4} h-${NODE_W} z" fill="${colors.header}"/>`)
    parts.push(`<line x1="0" y1="${HEADER_H}" x2="${NODE_W}" y2="${HEADER_H}" stroke="${colors.border}"/>`)
    parts.push(`<text x="10" y="${HEADER_H / 2 + 4}" font-size="11" font-weight="600" fill="${colors.text}" ${font}>${esc(clip(t.name, 34))}</text>`)
    t.columns.forEach((c, i) => {
      const y = HEADER_H + i * COL_H + COL_H / 2 + 4
      let x = 10
      if (c.pk) { parts.push(`<text x="${x}" y="${y}" font-size="9" font-weight="700" fill="${colors.pk}" ${font}>PK</text>`); x += 16 }
      if (c.fk) { parts.push(`<text x="${x}" y="${y}" font-size="9" font-weight="700" fill="${colors.fk}" ${font}>FK</text>`); x += 16 }
      parts.push(`<text x="${x}" y="${y}" font-size="10" fill="${colors.text}" ${font}>${esc(clip(c.name, 28))}</text>`)
      parts.push(`<text x="${NODE_W - 10}" y="${y}" font-size="9" text-anchor="end" fill="${colors.muted}" ${font}>${esc(clip(c.type, 14))}</text>`)
    })
    if (t.more > 0) {
      parts.push(`<text x="${NODE_W / 2}" y="${HEADER_H + t.columns.length * COL_H + COL_H / 2 + 4}" font-size="9" text-anchor="middle" fill="${colors.muted}" ${font}>+ ${t.more}</text>`)
    }
    parts.push('</g>')
  }
  parts.push('</svg>')
  return { svg: parts.join('\n'), width, height }
}
