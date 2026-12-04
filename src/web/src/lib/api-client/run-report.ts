// The collection runner's report: summary, JUnit XML and a self-contained HTML page.

export type ReportCheck = { name: string; passed: boolean; error?: string | undefined }
export type ReportEntry = {
  name: string
  method: string
  url: string
  status: number | null
  durationMs: number
  /** Network error, script error or the reason it was skipped. */
  error?: string | undefined
  skipped?: string | undefined
  checks: ReportCheck[]
}
export type ReportIteration = { index: number; data: Record<string, string> | null; entries: ReportEntry[] }
export type RunReport = { title: string; startedAt: string; durationMs: number; iterations: ReportIteration[] }
export type RunSummary = { requests: number; passed: number; failed: number; skipped: number; checks: number; checksPassed: number }

export function entryPassed(e: ReportEntry): boolean {
  return !e.skipped && !e.error && e.checks.every((c) => c.passed)
}

export function summarize(iterations: ReportIteration[]): RunSummary {
  const s: RunSummary = { requests: 0, passed: 0, failed: 0, skipped: 0, checks: 0, checksPassed: 0 }
  for (const it of iterations) {
    for (const e of it.entries) {
      s.requests++
      if (e.skipped) s.skipped++
      else if (entryPassed(e)) s.passed++
      else s.failed++
      s.checks += e.checks.length
      s.checksPassed += e.checks.filter((c) => c.passed).length
    }
  }
  return s
}

function xml(s: string): string {
  return s
    // eslint-disable-next-line no-control-regex
    .replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f]/g, '')
    .replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;').replace(/'/g, '&apos;')
}

const seconds = (ms: number) => (ms / 1000).toFixed(3)

function iterationName(it: ReportIteration, count: number): string {
  const values = it.data ? Object.entries(it.data).map(([k, v]) => `${k}=${v}`).join(', ') : ''
  if (count <= 1 && !values) return ''
  return `#${it.index + 1}${values ? ` (${values.length > 120 ? `${values.slice(0, 119)}…` : values})` : ''}`
}

/** One `<testsuite>` per iteration, one `<testcase>` per request; failed checks and errors become `<failure>`. */
export function toJUnitXml(report: RunReport): string {
  const total = summarize(report.iterations)
  const count = report.iterations.length
  const lines = [
    '<?xml version="1.0" encoding="UTF-8"?>',
    `<testsuites name="${xml(report.title)}" tests="${total.requests}" failures="${total.failed}" skipped="${total.skipped}" time="${seconds(report.durationMs)}">`,
  ]
  for (const it of report.iterations) {
    const s = summarize([it])
    const suffix = iterationName(it, count)
    const suite = suffix ? `${report.title} ${suffix}` : report.title
    const time = it.entries.reduce((n, e) => n + e.durationMs, 0)
    lines.push(`  <testsuite name="${xml(suite)}" tests="${s.requests}" failures="${s.failed}" skipped="${s.skipped}" time="${seconds(time)}" timestamp="${xml(report.startedAt)}">`)
    for (const e of it.entries) {
      lines.push(`    <testcase classname="${xml(suite)}" name="${xml(`${e.method} ${e.name}`)}" time="${seconds(e.durationMs)}">`)
      if (e.skipped) lines.push(`      <skipped message="${xml(e.skipped)}"/>`)
      else {
        if (e.error) lines.push(`      <failure message="${xml(e.error)}" type="error">${xml(`${e.method} ${e.url}`)}</failure>`)
        for (const c of e.checks.filter((x) => !x.passed)) {
          lines.push(`      <failure message="${xml(c.name)}" type="assertion">${xml(c.error ?? '')}</failure>`)
        }
      }
      lines.push('    </testcase>')
    }
    lines.push('  </testsuite>')
  }
  lines.push('</testsuites>', '')
  return lines.join('\n')
}

function html(s: string): string {
  return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;')
}

export type HtmlReportLabels = {
  lang: string
  iteration: string
  requests: string
  passed: string
  failed: string
  skipped: string
  checks: string
  duration: string
  startedAt: string
}

/** A standalone HTML page (inline CSS, no script) with the summary and every iteration. */
export function toHtmlReport(report: RunReport, labels: HtmlReportLabels): string {
  const s = summarize(report.iterations)
  const count = report.iterations.length
  const badge = (ok: boolean | null) => (ok === null ? '<span class="b skip">–</span>' : ok ? '<span class="b ok">✓</span>' : '<span class="b ko">✗</span>')
  const iterations = report.iterations.map((it) => {
    const is = summarize([it])
    const name = iterationName(it, count)
    const rows = it.entries.map((e) => {
      const details = [
        e.skipped ? `<div class="muted">${html(e.skipped)}</div>` : '',
        e.error ? `<div class="err">${html(e.error)}</div>` : '',
        ...e.checks.map((c) => `<div class="${c.passed ? 'okt' : 'err'}">${c.passed ? '✓' : '✗'} ${html(c.name)}${c.error ? ` — ${html(c.error)}` : ''}</div>`),
      ].join('')
      return `<tr><td>${badge(e.skipped ? null : entryPassed(e))}</td><td><span class="m">${html(e.method)}</span> ${html(e.name)}<div class="url">${html(e.url)}</div>${details}</td><td>${e.status ?? ''}</td><td class="r">${e.durationMs} ms</td><td class="r">${e.checks.filter((c) => c.passed).length}/${e.checks.length}</td></tr>`
    }).join('\n')
    const head = name ? `<h2>${badge(is.failed === 0)} ${html(labels.iteration)} ${html(name)}</h2>` : ''
    return `<section>${head}<table><tbody>\n${rows}\n</tbody></table></section>`
  }).join('\n')
  return `<!doctype html>
<html lang="${html(labels.lang)}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>${html(report.title)}</title>
<style>
body{font:14px/1.45 system-ui,-apple-system,Segoe UI,sans-serif;margin:24px;color:#1f2328;background:#fff}
h1{font-size:20px;margin:0 0 4px}h2{font-size:14px;margin:20px 0 6px}
.muted{color:#6e7781}.sum{display:flex;gap:18px;flex-wrap:wrap;margin:12px 0 8px;padding:10px 14px;border:1px solid #d0d7de;border-radius:8px}
.sum b{font-size:16px}table{width:100%;border-collapse:collapse}td{border-top:1px solid #eaeef2;padding:6px 8px;vertical-align:top}
.r{text-align:right;white-space:nowrap}.m{font:600 11px ui-monospace,monospace;padding:1px 5px;border-radius:4px;background:#eaeef2}
.url{font:12px ui-monospace,monospace;color:#6e7781;word-break:break-all}.b{display:inline-block;width:18px;text-align:center;font-weight:700}
.ok,.okt{color:#1a7f37}.ko,.err{color:#cf222e}.skip{color:#6e7781}.err,.okt{font-size:12px}
</style></head><body>
<h1>${html(report.title)}</h1>
<div class="muted">${html(labels.startedAt)} ${html(report.startedAt)}</div>
<div class="sum"><span>${html(labels.requests)} <b>${s.requests}</b></span><span class="ok">${html(labels.passed)} <b>${s.passed}</b></span><span class="ko">${html(labels.failed)} <b>${s.failed}</b></span><span class="skip">${html(labels.skipped)} <b>${s.skipped}</b></span><span>${html(labels.checks)} <b>${s.checksPassed}/${s.checks}</b></span><span>${html(labels.duration)} <b>${report.durationMs} ms</b></span></div>
${iterations}
</body></html>
`
}
