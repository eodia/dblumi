import { useEffect, useMemo, useState } from 'react'
import { useInfiniteQuery, useMutation, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { Ban, CheckCircle2, Copy, History, Loader2, PlusSquare, Search, TextCursorInput, Trash2, XCircle } from 'lucide-react'
import { historyApi, HISTORY_KEY, type HistoryEntry, type HistoryStatus } from '@/api/history'
import type { Connection } from '@/api/connections'
import { useEditorStore } from '@/stores/editor.store'
import { setHistoryOpen, useHistoryStore } from '@/stores/history.store'
import { historyTarget, migrateLegacyHistory, sqlPreview } from '@/lib/query-history'
import { tokenize, type Token } from '@/components/copilot/SqlHighlight'
import { DriverIcon } from '@/components/ui/driver-icon'
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Input } from '@/components/ui/input'
import { Button } from '@/components/ui/button'
import { copyText, cn } from '@/lib/utils'
import { useI18n } from '@/i18n'
import { Select } from '@/components/ui/select'
import { Tip } from '@/components/ui/tooltip'

const PAGE_SIZE = 50
const ALL = '__all__'

const TOKEN_CLASSES: Record<Token['type'], string> = {
  keyword: 'text-primary font-medium',
  string: 'text-warning',
  number: 'text-success',
  comment: 'text-muted-foreground italic',
  operator: 'text-muted-foreground',
  function: 'text-foreground',
  text: 'text-foreground/90',
}

/** SQL coloured with the theme's colours (works in light and dark). */
export function HistorySql({ sql, className }: { sql: string; className?: string }) {
  const tokens = useMemo(() => tokenize(sql), [sql])
  return (
    <pre className={cn('text-[11px] leading-snug font-mono whitespace-pre-wrap break-all', className)}>
      {tokens.map((t, i) => <span key={i} className={TOKEN_CLASSES[t.type]}>{t.value}</span>)}
    </pre>
  )
}

export function StatusIcon({ status, className }: { status: HistoryStatus; className?: string }) {
  if (status === 'success') return <CheckCircle2 className={cn('h-3.5 w-3.5 text-success', className)} />
  if (status === 'error') return <XCircle className={cn('h-3.5 w-3.5 text-destructive', className)} />
  return <Ban className={cn('h-3.5 w-3.5 text-muted-foreground', className)} />
}

export function formatDuration(ms: number): string {
  if (ms < 1000) return `${ms} ms`
  if (ms < 60_000) return `${(ms / 1000).toFixed(ms < 10_000 ? 2 : 1)} s`
  return `${Math.floor(ms / 60_000)} min ${Math.round((ms % 60_000) / 1000)} s`
}

/**
 * Refreshes the history once the runs of the editor end (the server records
 * them asynchronously, hence the short delay), and moves the former
 * browser-only history to the server once.
 */
function useHistorySync() {
  const qc = useQueryClient()
  useEffect(() => {
    void migrateLegacyHistory(historyApi.import).then(() => qc.invalidateQueries({ queryKey: HISTORY_KEY }))
    const running = (s: ReturnType<typeof useEditorStore.getState>) =>
      s.tabs.reduce((n, t) => n + (t.result.status === 'running' ? 1 : 0) + t.panels.filter((p) => p.status === 'running').length, 0)
    let timer: ReturnType<typeof setTimeout> | undefined
    const unsubscribe = useEditorStore.subscribe((state, prev) => {
      if (running(state) < running(prev)) {
        clearTimeout(timer)
        timer = setTimeout(() => void qc.invalidateQueries({ queryKey: HISTORY_KEY }), 400)
      }
    })
    return () => { unsubscribe(); clearTimeout(timer) }
  }, [qc])
}

type Props = {
  connections: Connection[]
  /** Shows the SQL editor (the panel can be opened from another page). */
  onOpenEditor: () => void
}

export function QueryHistoryPanel({ connections, onOpenEditor }: Props) {
  useHistorySync()
  const open = useHistoryStore((s) => s.open)
  const { t, locale } = useI18n()
  const qc = useQueryClient()
  const activeConnectionId = useEditorStore((s) => s.activeConnectionId)
  const [search, setSearch] = useState('')
  const [q, setQ] = useState('')
  const [connectionId, setConnectionId] = useState<string>(ALL)
  const [status, setStatus] = useState<HistoryStatus | ''>('')
  const [confirmClear, setConfirmClear] = useState(false)

  // Each opening starts on the current connection.
  useEffect(() => {
    if (open) {
      setConnectionId(activeConnectionId ?? ALL)
      setConfirmClear(false)
    }
  }, [open, activeConnectionId])

  useEffect(() => {
    const id = setTimeout(() => setQ(search.trim()), 250)
    return () => clearTimeout(id)
  }, [search])

  const filters = { connectionId: connectionId === ALL ? null : connectionId, q, status: status || null, limit: PAGE_SIZE }
  const list = useInfiniteQuery({
    queryKey: [...HISTORY_KEY, 'list', filters],
    queryFn: ({ pageParam }) => historyApi.list(filters, pageParam),
    initialPageParam: null as string | null,
    getNextPageParam: (last) => last.nextCursor,
    enabled: open,
  })
  const entries = list.data?.pages.flatMap((p) => p.entries) ?? []

  const remove = useMutation({
    mutationFn: historyApi.delete,
    onSuccess: () => qc.invalidateQueries({ queryKey: HISTORY_KEY }),
    onError: (e) => toast.error(e instanceof Error ? e.message : String(e)),
  })
  const clear = useMutation({
    mutationFn: () => historyApi.clear(filters.connectionId),
    onSuccess: () => { setConfirmClear(false); return qc.invalidateQueries({ queryKey: HISTORY_KEY }) },
    onError: (e) => toast.error(e instanceof Error ? e.message : String(e)),
  })

  const dateFormat = useMemo(
    () => new Intl.DateTimeFormat(locale, { dateStyle: 'short', timeStyle: 'medium' }),
    [locale],
  )

  const openInTab = (e: HistoryEntry) => {
    const conn = connections.find((c) => c.id === e.connectionId)
    const target = conn ? historyTarget(e, conn.database) : null
    if (!target) { toast.error(t('history.noConnection')); return }
    useEditorStore.getState().openQueryOn(target, e.sql)
    setHistoryOpen(false)
    onOpenEditor()
  }

  const canInsert = useEditorStore((s) => s.tabs.find((tab) => tab.id === s.activeTabId)?.kind === 'query')
  const insert = (e: HistoryEntry) => {
    const { tabs, activeTabId, setSql } = useEditorStore.getState()
    const tab = tabs.find((x) => x.id === activeTabId)
    if (!tab || tab.kind !== 'query') return
    const current = tab.sql.trimEnd()
    setSql(current ? `${current}\n\n${e.sql}` : e.sql)
    setHistoryOpen(false)
    onOpenEditor()
  }

  const copy = async (e: HistoryEntry) => {
    try { await copyText(e.sql); toast.success(t('history.copied')) }
    catch { toast.error(t('history.copyFailed')) }
  }

  const selectClass = 'h-7 rounded-md border border-input bg-background px-2 text-xs focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring'

  return (
    <Sheet open={open} onOpenChange={setHistoryOpen}>
      <SheetContent side="right" className="w-full sm:max-w-xl p-0 flex flex-col gap-0">
        <SheetHeader className="px-4 pt-4 pb-3 border-b border-border-subtle space-y-1">
          <SheetTitle className="flex items-center gap-2 text-base">
            <History className="h-4 w-4" />
            {t('history.title')}
          </SheetTitle>
          <SheetDescription className="text-xs">{t('history.description')}</SheetDescription>
        </SheetHeader>

        <div className="px-4 py-2 border-b border-border-subtle flex flex-wrap items-center gap-2">
          <div className="relative flex-1 min-w-[160px]">
            <Search className="absolute left-2 top-1/2 -translate-y-1/2 h-3 w-3 text-muted-foreground pointer-events-none" />
            <Input
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              className="h-7 pl-7 text-xs"
              placeholder={t('history.search')}
              aria-label={t('history.search')}
            />
          </div>
          <Select className={cn(selectClass, 'max-w-[160px]')} value={connectionId} onValueChange={(v) => setConnectionId(v)} aria-label={t('history.connection')}>
            <option value={ALL}>{t('history.allConnections')}</option>
            {connections.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
          </Select>
          <Select className={selectClass} value={status} onValueChange={(v) => setStatus(v as HistoryStatus | '')} aria-label={t('history.status')}>
            <option value="">{t('history.allStatuses')}</option>
            <option value="success">{t('history.status.success')}</option>
            <option value="error">{t('history.status.error')}</option>
            <option value="cancelled">{t('history.status.cancelled')}</option>
          </Select>
          {confirmClear ? (
            <Button size="sm" variant="destructive" className="h-7 text-xs" disabled={clear.isPending} onClick={() => clear.mutate()}>
              {filters.connectionId ? t('history.confirmClearConnection') : t('history.confirmClear')}
            </Button>
          ) : (
            <Button size="sm" variant="ghost" className="h-7 text-xs gap-1" disabled={entries.length === 0} onClick={() => setConfirmClear(true)}>
              <Trash2 className="h-3 w-3" />
              {t('history.clear')}
            </Button>
          )}
        </div>

        <div className="flex-1 min-h-0 overflow-auto">
          {list.isLoading ? (
            <div className="flex justify-center py-8"><Loader2 className="h-4 w-4 animate-spin text-muted-foreground" /></div>
          ) : list.isError ? (
            <p className="px-4 py-6 text-xs text-destructive">{list.error instanceof Error ? list.error.message : String(list.error)}</p>
          ) : entries.length === 0 ? (
            <p className="px-4 py-6 text-xs text-muted-foreground">{q || status ? t('history.noMatch') : t('history.empty')}</p>
          ) : (
            <ul className="divide-y divide-border-subtle">
              {entries.map((e) => (
                <li key={e.id} className="group px-4 py-2.5 hover:bg-surface-raised/50">
                  <div className="flex items-center gap-2 text-[11px] text-muted-foreground">
                    <StatusIcon status={e.status} />
                    <Tip label={e.executedAt}><time dateTime={e.executedAt}>{dateFormat.format(new Date(e.executedAt))}</time></Tip>
                    {e.driver && <DriverIcon driver={e.driver} className="h-3 w-3" />}
                    <Tip label={e.connectionId ? undefined : t('history.deletedConnection')}><span className={cn('truncate max-w-[180px]', !e.connectionId && 'line-through')}>
                      {e.connectionName ?? t('history.unknownConnection')}{e.database ? ` · ${e.database}` : ''}
                    </span></Tip>
                    <span className="ml-auto flex-shrink-0 tabular-nums">{formatDuration(e.durationMs)}</span>
                    {e.rowCount !== null && <span className="flex-shrink-0 tabular-nums">{t(e.rowCount === 1 ? 'history.row' : 'history.rows', { count: e.rowCount })}</span>}
                  </div>
                  <Tip label={e.connectionId ? t('history.openInTab') : undefined}><button aria-label={e.connectionId ? t('history.openInTab') : undefined}
                    type="button"
                    className="mt-1 w-full text-left rounded focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring disabled:cursor-default"
                    disabled={!e.connectionId}
                    onClick={() => openInTab(e)}
                  >
                    <HistorySql sql={sqlPreview(e.sql)} />
                  </button></Tip>
                  {e.error && <p className="mt-1 text-[11px] text-destructive line-clamp-2 break-all">{e.error}</p>}
                  <div className="mt-1 flex items-center gap-1 opacity-60 group-hover:opacity-100 group-focus-within:opacity-100 transition-opacity">
                    <Button size="sm" variant="ghost" className="h-6 px-1.5 text-[11px] gap-1" disabled={!e.connectionId} onClick={() => openInTab(e)}>
                      <PlusSquare className="h-3 w-3" />{t('history.openInTab')}
                    </Button>
                    <Button size="sm" variant="ghost" className="h-6 px-1.5 text-[11px] gap-1" disabled={!canInsert} onClick={() => insert(e)}>
                      <TextCursorInput className="h-3 w-3" />{t('history.insert')}
                    </Button>
                    <Button size="sm" variant="ghost" className="h-6 px-1.5 text-[11px] gap-1" onClick={() => void copy(e)}>
                      <Copy className="h-3 w-3" />{t('history.copy')}
                    </Button>
                    <Tip label={t('history.delete')}><Button
                      size="sm"
                      variant="ghost"
                      className="h-6 px-1.5 text-[11px] gap-1 ml-auto text-muted-foreground hover:text-destructive"
                      disabled={remove.isPending}
                      onClick={() => remove.mutate(e.id)}
                      aria-label={t('history.delete')}
                    >
                      <Trash2 className="h-3 w-3" />
                    </Button></Tip>
                  </div>
                </li>
              ))}
            </ul>
          )}
          {list.hasNextPage && (
            <div className="flex justify-center py-3">
              <Button size="sm" variant="outline" className="h-7 text-xs" disabled={list.isFetchingNextPage} onClick={() => void list.fetchNextPage()}>
                {list.isFetchingNextPage && <Loader2 className="h-3 w-3 animate-spin mr-1" />}
                {t('history.loadMore')}
              </Button>
            </div>
          )}
        </div>
      </SheetContent>
    </Sheet>
  )
}
