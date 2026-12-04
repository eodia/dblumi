import { useMemo, useRef, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useVirtualizer } from '@tanstack/react-virtual'
import {
  CheckCircle2, ChevronDown, ChevronRight, Download, Loader2, MinusCircle, Play, RotateCcw, Square, Table2, XCircle,
} from 'lucide-react'
import { toast } from 'sonner'
import type { ApiRequest } from '@/lib/api-client/types'
import { datasetQuery, datasetsQuery } from '@/api/api-client'
import { readDatasetFile, rowData, rowSummary, type DatasetTable } from '@/lib/api-client/datasets'
import { entryPassed, summarize, toHtmlReport, toJUnitXml, type ReportEntry, type ReportIteration, type RunReport } from '@/lib/api-client/run-report'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Checkbox } from '@/components/ui/checkbox'
import { Select } from '@/components/ui/select'
import { Tip } from '@/components/ui/tooltip'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { closeApiDialog, useCollection } from './api.store'
import { EnvironmentSelect, useSelectedEnvironment } from './ApiRequestEditor'
import { errorMessage, MethodBadge, statusClass } from './common'
import { DatasetsDialog } from './DatasetsDialog'
import { DatasetHelp, downloadText, fileSafe } from './datasets-ui'
import { executeRequest, isAborted, orderedRequests, type RunOutcome } from './run'

type Entry = {
  request: ApiRequest
  state: 'pending' | 'running' | 'done' | 'skipped'
  outcome?: RunOutcome | undefined
  error?: string | undefined
  skipped?: string | undefined
}
type Iteration = { index: number; data: Record<string, string> | null; entries: Entry[] }
type Item = { kind: 'head'; i: number } | { kind: 'entry'; i: number; j: number }

const READ_METHODS = new Set(['GET', 'HEAD', 'OPTIONS'])
const NO_DATASET = ''
const FILE_DATASET = '__file__'
const IMPORT_FILE = '__import__'
const MAX_ITERATIONS = 1000
const FILE_ACCEPT = '.csv,.tsv,.txt,.json,.xlsx,.xls'

function toReportEntry(e: Entry): ReportEntry {
  const r = e.outcome?.result
  const errors = e.outcome?.errors ?? []
  const error = e.error ?? r?.error ?? (errors.length ? errors.join(' · ') : undefined)
  return {
    name: e.request.name,
    method: (e.outcome?.sent.method ?? e.request.spec.method).toUpperCase(),
    url: r?.request.url ?? e.outcome?.sent.url ?? e.request.spec.url,
    status: r?.status ?? null,
    durationMs: r?.durationMs ?? 0,
    error,
    skipped: e.skipped,
    checks: e.outcome?.tests ?? [],
  }
}

const finished = (e: Entry) => e.state === 'done' || e.state === 'skipped'
const failedEntry = (e: Entry) => e.state === 'done' && !entryPassed(toReportEntry(e))

export function RunnerDialog({ collectionId, folderId }: { collectionId: string; folderId: string | null }) {
  const { t, locale } = useI18n()
  const qc = useQueryClient()
  const { data: detail } = useCollection(collectionId)
  const envId = useSelectedEnvironment(collectionId, detail)
  const datasets = useQuery(datasetsQuery(collectionId)).data ?? []
  const [source, setSource] = useState(NO_DATASET)
  const [quick, setQuick] = useState<{ name: string; table: DatasetTable } | null>(null)
  const [iterationCount, setIterationCount] = useState('1')
  const [delay, setDelay] = useState('0')
  const [stopOnFailure, setStopOnFailure] = useState(false)
  const [its, setIts] = useState<Iteration[]>([])
  const [running, setRunning] = useState(false)
  const [stoppedOnFailure, setStoppedOnFailure] = useState(false)
  const [startedAt, setStartedAt] = useState('')
  const [durationMs, setDurationMs] = useState(0)
  const [onlyFailed, setOnlyFailed] = useState(false)
  const [openEntry, setOpenEntry] = useState<string | null>(null)
  const [groupOpen, setGroupOpen] = useState<Record<number, boolean>>({})
  const [managing, setManaging] = useState(false)
  const abort = useRef<AbortController | null>(null)
  const fileRef = useRef<HTMLInputElement>(null)
  const scrollRef = useRef<HTMLDivElement>(null)
  const folder = folderId ? detail?.folders.find((f) => f.id === folderId) : undefined
  const requests = useMemo(() => orderedRequests(detail, folderId), [detail, folderId])
  const canWrite = detail?.access === 'write'
  const title = folder?.name ?? detail?.collection.name ?? ''

  const update = (i: number, j: number, patch: Partial<Entry>) => setIts((prev) => {
    const it = prev[i]
    if (!it) return prev
    const next = prev.slice()
    next[i] = { ...it, entries: it.entries.map((e, k) => (k === j ? { ...e, ...patch } : e)) }
    return next
  })

  const plan = async (): Promise<(Record<string, string> | null)[] | null> => {
    if (source === NO_DATASET) {
      const n = Math.min(MAX_ITERATIONS, Math.max(1, Math.floor(Number(iterationCount)) || 1))
      return Array.from({ length: n }, () => null)
    }
    let table: DatasetTable | undefined
    try {
      table = source === FILE_DATASET ? quick?.table : await qc.fetchQuery(datasetQuery(collectionId, source))
    } catch (e) {
      toast.error(errorMessage(e))
      return null
    }
    if (!table || !table.rows.length) {
      toast.error(t('api.runner.datasetEmpty'))
      return null
    }
    return table.rows.map((r) => rowData(table.columns, r))
  }

  /** Runs the given (iteration, request) pairs in order, updating `its` as they complete. */
  const runTargets = async (iterations: Iteration[], targets: [number, number][]) => {
    setRunning(true)
    setStoppedOnFailure(false)
    const ctrl = new AbortController()
    abort.current = ctrl
    const wait = Math.max(0, Number(delay) || 0)
    const t0 = performance.now()
    for (let k = 0; k < targets.length; k++) {
      if (ctrl.signal.aborted) break
      const [i, j] = targets[k]!
      const it = iterations[i]!
      const req = it.entries[j]!.request
      if (!canWrite && !READ_METHODS.has(req.spec.method.toUpperCase())) {
        update(i, j, { state: 'skipped', skipped: t('api.runner.readOnlySkip'), outcome: undefined, error: undefined })
        continue
      }
      update(i, j, { state: 'running', outcome: undefined, error: undefined, skipped: undefined })
      let entry: Partial<Entry>
      try {
        const outcome = await executeRequest({
          collectionId, detail, spec: req.spec, requestId: req.id, folderId: req.folderId, name: req.name,
          environmentId: envId, signal: ctrl.signal,
          iteration: { index: i, count: iterations.length, data: it.data ?? {} },
        })
        entry = { state: 'done', outcome }
      } catch (e) {
        if (isAborted(e)) { update(i, j, { state: 'pending' }); break }
        entry = { state: 'done', error: errorMessage(e) }
      }
      update(i, j, entry)
      if (stopOnFailure && failedEntry({ ...it.entries[j]!, ...entry })) {
        setStoppedOnFailure(true)
        break
      }
      if (wait && k < targets.length - 1) await new Promise((r) => setTimeout(r, wait))
    }
    setDurationMs((d) => d + Math.round(performance.now() - t0))
    abort.current = null
    setRunning(false)
  }

  const run = async () => {
    const rows = await plan()
    if (!rows) return
    const iterations: Iteration[] = rows.map((data, index) => ({ index, data, entries: requests.map((request) => ({ request, state: 'pending' })) }))
    setIts(iterations)
    setGroupOpen({})
    setOpenEntry(null)
    setDurationMs(0)
    setStartedAt(new Date().toISOString())
    const targets: [number, number][] = []
    iterations.forEach((it, i) => it.entries.forEach((_, j) => targets.push([i, j])))
    await runTargets(iterations, targets)
  }

  const rerunFailed = async () => {
    const targets: [number, number][] = []
    its.forEach((it, i) => it.entries.forEach((e, j) => { if (failedEntry(e)) targets.push([i, j]) }))
    if (targets.length) await runTargets(its, targets)
  }

  const onQuickFile = async (file: File) => {
    try {
      const table = await readDatasetFile(file)
      if (!table.columns.length || !table.rows.length) { toast.error(t('api.runner.datasetEmpty')); return }
      setQuick({ name: file.name, table })
      setSource(FILE_DATASET)
    } catch (e) {
      toast.error(t('api.ds.importError', { error: errorMessage(e) }))
    }
  }

  // ── Display ──────────────────────────────────

  const preview: Iteration[] = useMemo(() => [{ index: 0, data: null, entries: requests.map((request) => ({ request, state: 'pending' as const })) }], [requests])
  const shown = its.length ? its : preview
  const multi = shown.length > 1 || shown[0]?.data !== null
  const report: RunReport = useMemo(() => ({
    title,
    startedAt,
    durationMs,
    iterations: its.map((it): ReportIteration => ({ index: it.index, data: it.data, entries: it.entries.filter(finished).map(toReportEntry) })),
  }), [its, title, startedAt, durationMs])
  const summary = summarize(report.iterations)
  const total = its.reduce((n, it) => n + it.entries.length, 0)
  const done = its.reduce((n, it) => n + it.entries.filter(finished).length, 0)

  const iterationFailed = (it: Iteration) => it.entries.some(failedEntry)
  const isOpen = (it: Iteration) => groupOpen[it.index] ?? (shown.length <= 10 || iterationFailed(it))

  const items: Item[] = useMemo(() => {
    const out: Item[] = []
    shown.forEach((it, i) => {
      if (onlyFailed && !iterationFailed(it)) return
      if (multi) out.push({ kind: 'head', i })
      if (multi && !isOpen(it)) return
      it.entries.forEach((e, j) => { if (!onlyFailed || failedEntry(e)) out.push({ kind: 'entry', i, j }) })
    })
    return out
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shown, onlyFailed, multi, groupOpen])

  const virt = useVirtualizer({ count: items.length, getScrollElement: () => scrollRef.current, estimateSize: () => 30, overscan: 10 })

  const exportReport = (kind: 'junit' | 'html') => {
    const name = `${fileSafe(title)}-${startedAt.slice(0, 19).replace(/[:T]/g, '-')}`
    if (kind === 'junit') downloadText(`${name}.xml`, toJUnitXml(report), 'application/xml')
    else downloadText(`${name}.html`, toHtmlReport(report, {
      lang: locale,
      iteration: t('api.runner.report.iteration'),
      requests: t('api.runner.report.requests'),
      passed: t('api.runner.report.passed'),
      failed: t('api.runner.report.failed'),
      skipped: t('api.runner.report.skipped'),
      checks: t('api.runner.report.tests'),
      duration: t('api.runner.report.duration'),
      startedAt: t('api.runner.report.startedAt'),
    }), 'text/html;charset=utf-8')
  }

  const statusIcon = (state: Entry['state'] | 'failed' | 'passed') => {
    switch (state) {
      case 'running': return <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin" />
      case 'skipped': return <MinusCircle className="h-3.5 w-3.5 shrink-0 text-text-muted" />
      case 'passed': return <CheckCircle2 className="h-3.5 w-3.5 shrink-0 text-emerald-600" />
      case 'failed': return <XCircle className="h-3.5 w-3.5 shrink-0 text-red-500" />
      default: return <span className="h-3.5 w-3.5 shrink-0 rounded-full border border-border" />
    }
  }

  const renderHead = (it: Iteration) => {
    const open = isOpen(it)
    const state = it.entries.some((e) => e.state === 'running') ? 'running'
      : iterationFailed(it) ? 'failed'
      : it.entries.length && it.entries.every(finished) ? 'passed' : 'pending'
    const ok = it.entries.filter((e) => e.state === 'done' && !failedEntry(e)).length
    const ms = it.entries.reduce((n, e) => n + (e.outcome?.result?.durationMs ?? 0), 0)
    const values = it.data ? rowSummary(it.data, 120) : ''
    return (
      <button className="flex w-full items-center gap-2 bg-surface-raised/60 px-2 py-1.5 text-left text-xs font-medium hover:bg-surface-raised" onClick={() => setGroupOpen((g) => ({ ...g, [it.index]: !open }))}>
        {open ? <ChevronDown className="h-3 w-3 shrink-0" /> : <ChevronRight className="h-3 w-3 shrink-0" />}
        {statusIcon(state)}
        <span className="shrink-0">{t('api.runner.iteration', { n: it.index + 1 })}</span>
        {values && <span className="min-w-0 flex-1 truncate font-mono font-normal text-text-muted">— {values}</span>}
        <span className="ml-auto shrink-0 font-normal text-text-muted">{ok}/{it.entries.length}{ms ? ` · ${ms} ms` : ''}</span>
      </button>
    )
  }

  const renderEntry = (i: number, row: Entry) => {
    const r = row.outcome?.result
    const key = `${i}:${row.request.id}`
    const expanded = openEntry === key
    const state = row.state === 'done' ? (failedEntry(row) ? 'failed' : 'passed') : row.state
    return (
      <div className="text-xs">
        <button className={cn('flex w-full items-center gap-2 py-1.5 pr-2 text-left hover:bg-surface-raised', multi ? 'pl-6' : 'pl-2')} onClick={() => setOpenEntry(expanded ? null : key)}>
          {row.outcome || row.error || row.skipped ? (expanded ? <ChevronDown className="h-3 w-3 shrink-0" /> : <ChevronRight className="h-3 w-3 shrink-0" />) : <span className="w-3 shrink-0" />}
          {statusIcon(state)}
          <MethodBadge method={row.request.spec.method} />
          <span className="flex-1 truncate">{row.request.name}</span>
          {r && (
            <>
              <span className={cn('rounded px-1.5 py-0.5 text-[10px] font-medium', statusClass(r.status ?? null, r.error))}>{r.error ? t('api.resp.error') : r.status}</span>
              <span className="w-16 text-right text-text-muted">{r.durationMs} ms</span>
            </>
          )}
          {row.outcome && row.outcome.tests.length > 0 && <span className="w-12 text-right text-text-muted">{row.outcome.tests.filter((x) => x.passed).length}/{row.outcome.tests.length}</span>}
        </button>
        {expanded && (
          <div className={cn('space-y-1 bg-surface-raised/40 py-2 pr-3', multi ? 'pl-12' : 'pl-8')}>
            {row.skipped && <p className="text-text-muted">{row.skipped}</p>}
            {row.error && <p className="text-red-500">{row.error}</p>}
            {r?.error && <p className="text-red-500">{r.error}</p>}
            {r && <p className="truncate font-mono text-text-muted">{r.request.method} {r.request.url}</p>}
            {row.outcome?.errors.map((e, k) => <p key={`e${k}`} className="text-red-500">{t('api.resp.scriptError')}: {e}</p>)}
            {row.outcome?.tests.map((x, k) => (
              <p key={k} className={cn('flex items-center gap-1.5', x.passed ? 'text-emerald-600' : 'text-red-500')}>
                {x.passed ? <CheckCircle2 className="h-3 w-3 shrink-0" /> : <XCircle className="h-3 w-3 shrink-0" />}{x.name}{x.error ? ` — ${x.error}` : ''}
              </p>
            ))}
          </div>
        )}
      </div>
    )
  }

  return (
    <Dialog open onOpenChange={(o) => { if (!o) { abort.current?.abort(); closeApiDialog() } }}>
      <DialogContent className="sm:max-w-[900px] h-[80vh] flex flex-col gap-3">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2 text-base">
            <Play className="h-4 w-4" />{t('api.runner.title', { name: title })}
          </DialogTitle>
        </DialogHeader>
        <div className="flex flex-wrap items-center gap-x-3 gap-y-2 text-xs">
          <span className="text-text-muted">{t('api.runner.count', { count: requests.length })}</span>
          <EnvironmentSelect collectionId={collectionId} detail={detail} className="w-48" />
          <div className="flex items-center gap-1.5">
            <span className="text-text-muted">{t('api.runner.dataset')}</span>
            <Select
              value={source}
              disabled={running}
              className="h-8 w-56 text-xs"
              aria-label={t('api.runner.dataset')}
              onValueChange={(v) => { if (v === IMPORT_FILE) fileRef.current?.click(); else setSource(v) }}
            >
              <option value={NO_DATASET}>{t('api.runner.noDataset')}</option>
              {datasets.map((d) => <option key={d.id} value={d.id}>{t('api.runner.datasetOption', { name: d.name, count: d.rowCount })}</option>)}
              {quick && <option value={FILE_DATASET}>{t('api.runner.fileDataset', { name: quick.name, count: quick.table.rows.length })}</option>}
              <option value={IMPORT_FILE}>{t('api.runner.quickImport')}</option>
            </Select>
            <input ref={fileRef} type="file" accept={FILE_ACCEPT} className="hidden" onChange={(e) => { const f = e.target.files?.[0]; e.target.value = ''; if (f) void onQuickFile(f) }} />
            <Tip label={t('api.runner.manageDatasets')}>
              <Button variant="ghost" size="sm" className="h-8 w-8 p-0" aria-label={t('api.runner.manageDatasets')} disabled={running} onClick={() => setManaging(true)}>
                <Table2 className="h-3.5 w-3.5" />
              </Button>
            </Tip>
            <DatasetHelp runner />
          </div>
          {source === NO_DATASET && (
            <label className="flex items-center gap-1.5 text-text-muted">
              {t('api.runner.iterations')}
              <Input className="h-7 w-16 text-xs" type="number" min={1} max={MAX_ITERATIONS} value={iterationCount} onChange={(e) => setIterationCount(e.target.value)} disabled={running} />
            </label>
          )}
          <label className="flex items-center gap-1.5 text-text-muted">
            {t('api.runner.delay')}
            <Input className="h-7 w-20 text-xs" type="number" min={0} value={delay} onChange={(e) => setDelay(e.target.value)} disabled={running} />
          </label>
          <label className="flex items-center gap-1.5 text-text-muted">
            <Checkbox checked={stopOnFailure} onCheckedChange={(v) => setStopOnFailure(v === true)} disabled={running} />
            {t('api.runner.stopOnFailure')}
          </label>
          <div className="ml-auto flex gap-2">
            {running ? (
              <Button size="sm" variant="destructive" className="h-8 gap-1.5" onClick={() => abort.current?.abort()}><Square className="h-3.5 w-3.5" />{t('api.runner.stop')}</Button>
            ) : (
              <Button size="sm" className="h-8 gap-1.5" disabled={!requests.length} onClick={() => void run()}><Play className="h-3.5 w-3.5" />{t('api.runner.run')}</Button>
            )}
          </div>
        </div>
        {its.length > 0 && (
          <div className="flex flex-wrap items-center gap-x-4 gap-y-1 rounded-md border border-border px-3 py-2 text-xs">
            {its.length > 1 && <span className="text-text-muted">{t('api.runner.iterationsCount', { count: its.length })}</span>}
            <span className="text-text-muted">{t('api.runner.requestsDone', { done, total })}</span>
            <span className="text-emerald-600">{t('api.runner.passed', { count: summary.passed })}</span>
            <span className="text-red-500">{t('api.runner.failed', { count: summary.failed })}</span>
            {summary.skipped > 0 && <span className="text-text-muted">{t('api.runner.skipped', { count: summary.skipped })}</span>}
            <span className="text-text-muted">{t('api.resp.testsSummary', { passed: summary.checksPassed, total: summary.checks })}</span>
            <span className="text-text-muted">{durationMs} ms</span>
            {running && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {stoppedOnFailure && !running && <span className="text-amber-600">{t('api.runner.stoppedOnFailure')}</span>}
            <div className="ml-auto flex items-center gap-1.5">
              <div className="flex rounded-md border border-border p-0.5">
                <button className={cn('rounded px-2 py-0.5', !onlyFailed ? 'bg-surface-raised text-foreground' : 'text-text-muted hover:text-foreground')} onClick={() => setOnlyFailed(false)}>{t('api.runner.filterAll')}</button>
                <button className={cn('rounded px-2 py-0.5', onlyFailed ? 'bg-surface-raised text-foreground' : 'text-text-muted hover:text-foreground')} onClick={() => setOnlyFailed(true)}>{t('api.runner.filterFailed')}</button>
              </div>
              <Button variant="outline" size="sm" className="h-7 gap-1.5 text-xs" disabled={running || summary.failed === 0} onClick={() => void rerunFailed()}>
                <RotateCcw className="h-3.5 w-3.5" />{t('api.runner.rerunFailed')}
              </Button>
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button variant="outline" size="sm" className="h-7 gap-1.5 text-xs" disabled={running || summary.requests === 0}>
                    <Download className="h-3.5 w-3.5" />{t('api.runner.export')}<ChevronDown className="h-3 w-3 opacity-60" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end" className="w-44">
                  <DropdownMenuItem className="text-xs" onClick={() => exportReport('junit')}>{t('api.runner.exportJunit')}</DropdownMenuItem>
                  <DropdownMenuItem className="text-xs" onClick={() => exportReport('html')}>{t('api.runner.exportHtml')}</DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            </div>
          </div>
        )}
        <div ref={scrollRef} className="min-h-0 flex-1 overflow-y-auto rounded-md border border-border">
          <div className="relative w-full" style={{ height: virt.getTotalSize() }}>
            {virt.getVirtualItems().map((v) => {
              const item = items[v.index]!
              const it = shown[item.i]!
              return (
                <div key={v.key} data-index={v.index} ref={virt.measureElement} className="absolute left-0 top-0 w-full border-b border-border" style={{ transform: `translateY(${v.start}px)` }}>
                  {item.kind === 'head' ? renderHead(it) : renderEntry(item.i, it.entries[item.j]!)}
                </div>
              )
            })}
          </div>
          {requests.length === 0 && <p className="p-3 text-xs text-text-muted">{t('api.runner.empty')}</p>}
          {requests.length > 0 && onlyFailed && items.length === 0 && <p className="p-3 text-xs text-text-muted">{t('api.runner.noFailures')}</p>}
        </div>
        {managing && (
          <DatasetsDialog
            collectionId={collectionId}
            initialId={source !== NO_DATASET && source !== FILE_DATASET ? source : null}
            onClose={() => setManaging(false)}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}
