// src/web/src/components/overview/Supervision.tsx
import { useMemo, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  Activity, Ban, Check, ChevronDown, ChevronRight, Copy, Lock, Pause, Play, RefreshCw, Search, Skull, SquareTerminal, Timer, Users,
} from 'lucide-react'
import { toast } from 'sonner'
import { activityApi, blockingChains, formatDuration, type ActivitySession, type LockWait } from '@/api/activity'
import { useEditorStore } from '@/stores/editor.store'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { Tip } from '@/components/ui/tooltip'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { Select } from '@/components/ui/select'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { SlideToConfirm } from '@/components/ui/slide-to-confirm'

const REFRESH_MS = 5000
const THRESHOLDS = [1_000, 5_000, 30_000, 60_000, 300_000]

type Props = {
  connectionId: string
  database: string | null
  driverLabel: string
  /** Queries open on the session's own database (connections with a database level). */
  withDatabases: boolean
  canManage: boolean
  onNavigate: (page: 'sql-editor' | 'tables') => void
}

type Pending = { action: 'cancel' | 'kill'; session: ActivitySession }

function Section({ icon, title, count, right, children }: { icon: React.ReactNode; title: string; count?: number; right?: React.ReactNode; children: React.ReactNode }) {
  return (
    <section className="rounded-lg border border-border-subtle bg-card">
      <header className="flex items-center gap-2 border-b border-border-subtle px-3 py-2">
        <span className="text-muted-foreground">{icon}</span>
        <h3 className="text-sm font-medium">{title}</h3>
        {count != null && <span className="rounded-full bg-surface-raised px-1.5 text-[10px] font-semibold tabular-nums text-muted-foreground">{count}</span>}
        <div className="ml-auto flex items-center gap-3">{right}</div>
      </header>
      {children}
    </section>
  )
}

function QueryText({ sql, onOpen }: { sql: string | null; onOpen: () => void }) {
  const { t } = useI18n()
  const [open, setOpen] = useState(false)
  const [copied, setCopied] = useState(false)
  if (!sql) return <span className="text-xs text-muted-foreground">—</span>
  const copy = () => {
    void navigator.clipboard?.writeText(sql)
    setCopied(true)
    setTimeout(() => setCopied(false), 1200)
  }
  return (
    <div className="group/q flex min-w-0 items-start gap-1">
      <Tip label={t(open ? 'sup.collapse' : 'sup.expand')}>
        <button type="button" onClick={() => setOpen((o) => !o)} className="mt-px flex-shrink-0 rounded p-0.5 text-muted-foreground hover:text-foreground">
          {open ? <ChevronDown className="h-3 w-3" /> : <ChevronRight className="h-3 w-3" />}
        </button>
      </Tip>
      <code className={cn('min-w-0 flex-1 font-mono text-[11px] leading-4', open ? 'whitespace-pre-wrap break-all' : 'truncate')}>{sql}</code>
      <div className="flex flex-shrink-0 items-center opacity-0 transition-opacity group-hover/q:opacity-100 focus-within:opacity-100">
        <Tip label={t('sup.copy')}>
          <button type="button" onClick={copy} className="rounded p-0.5 text-muted-foreground hover:text-foreground" aria-label={t('sup.copy')}>
            {copied ? <Check className="h-3 w-3 text-emerald-500" /> : <Copy className="h-3 w-3" />}
          </button>
        </Tip>
        <Tip label={t('sup.openInEditor')}>
          <button type="button" onClick={onOpen} className="rounded p-0.5 text-muted-foreground hover:text-foreground" aria-label={t('sup.openInEditor')}>
            <SquareTerminal className="h-3 w-3" />
          </button>
        </Tip>
      </div>
    </div>
  )
}

function SessionActions({ session, canCancel, canKill, onAction }: { session: ActivitySession; canCancel: boolean; canKill: boolean; onAction: (p: Pending) => void }) {
  const { t } = useI18n()
  return (
    <div className="flex items-center justify-end gap-0.5">
      {canCancel && session.active && (
        <Tip label={t('sup.cancel')}>
          <button type="button" onClick={() => onAction({ action: 'cancel', session })} className="rounded p-1 text-muted-foreground hover:bg-amber-500/15 hover:text-amber-500" aria-label={t('sup.cancel')}>
            <Ban className="h-3.5 w-3.5" />
          </button>
        </Tip>
      )}
      {canKill && (
        <Tip label={t('sup.kill')}>
          <button type="button" onClick={() => onAction({ action: 'kill', session })} className="rounded p-1 text-muted-foreground hover:bg-destructive/15 hover:text-destructive" aria-label={t('sup.kill')}>
            <Skull className="h-3.5 w-3.5" />
          </button>
        </Tip>
      )}
    </div>
  )
}

function StateBadge({ session, blocking }: { session: ActivitySession; blocking: boolean }) {
  const { t } = useI18n()
  const blocked = session.blockedBy.length > 0
  return (
    <span className="flex flex-wrap items-center gap-1">
      <span className={cn(
        'rounded px-1.5 py-px text-[10px] font-medium',
        session.active ? 'bg-emerald-500/15 text-emerald-500' : 'bg-surface-raised text-muted-foreground',
      )}>
        {session.state ?? '—'}
      </span>
      {blocked && <span className="rounded bg-amber-500/15 px-1.5 py-px text-[10px] font-medium text-amber-500">{t('sup.blocked')}</span>}
      {blocking && <span className="rounded bg-destructive/15 px-1.5 py-px text-[10px] font-medium text-destructive">{t('sup.blocking')}</span>}
    </span>
  )
}

function sinceLabel(iso: string | null): string {
  if (!iso) return '—'
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return iso
  return d.toDateString() === new Date().toDateString() ? d.toLocaleTimeString() : d.toLocaleString()
}

export function Supervision({ connectionId, database, driverLabel, withDatabases, canManage, onNavigate }: Props) {
  const { t } = useI18n()
  const qc = useQueryClient()
  const [paused, setPaused] = useState(false)
  const [activeOnly, setActiveOnly] = useState(true)
  const [thisDbOnly, setThisDbOnly] = useState(false)
  const [filter, setFilter] = useState('')
  const [threshold, setThreshold] = useState(5_000)
  const [pending, setPending] = useState<Pending | null>(null)

  const queryKey = ['activity', connectionId, database ?? ''] as const
  const { data, error, isFetching, dataUpdatedAt, refetch } = useQuery({
    queryKey,
    queryFn: () => activityApi.get(connectionId, database),
    refetchInterval: paused ? false : REFRESH_MS,
    refetchIntervalInBackground: false,
    retry: false,
  })

  const end = useMutation({
    mutationFn: ({ action, session }: Pending) =>
      action === 'cancel' ? activityApi.cancel(connectionId, session.id, database) : activityApi.kill(connectionId, session.id, database),
    onSuccess: (_, { action, session }) => {
      toast.success(t(action === 'cancel' ? 'sup.cancelled' : 'sup.killed', { id: session.id }))
      setPending(null)
      void qc.invalidateQueries({ queryKey })
    },
    onError: (err) => {
      toast.error(err instanceof Error ? err.message : String(err))
      setPending(null)
    },
  })

  const sessions = useMemo(() => data?.sessions ?? [], [data])
  const byId = useMemo(() => new Map(sessions.map((s) => [s.id, s])), [sessions])
  const blockers = useMemo(() => new Set((data?.locks ?? []).map((l) => l.blockingId).concat(sessions.flatMap((s) => s.blockedBy))), [data, sessions])

  const shown = useMemo(() => {
    const f = filter.trim().toLowerCase()
    return sessions.filter((s) =>
      (!activeOnly || s.active || s.blockedBy.length > 0 || blockers.has(s.id))
      && (!thisDbOnly || !database || s.database === database)
      && (!f || [s.id, s.user, s.database, s.application, s.client, s.state, s.wait, s.query].some((v) => v?.toLowerCase().includes(f))))
  }, [sessions, activeOnly, thisDbOnly, database, filter, blockers])

  const slow = useMemo(
    () => sessions.filter((s) => s.active && (s.durationMs ?? 0) >= threshold).sort((a, b) => (b.durationMs ?? 0) - (a.durationMs ?? 0)),
    [sessions, threshold],
  )

  // Lock waits, plus the blockers only known from `blockedBy` (SQL Server, Oracle without lock rows).
  const locks = useMemo<LockWait[]>(() => {
    const list = [...(data?.locks ?? [])]
    for (const s of sessions) {
      for (const b of s.blockedBy) {
        if (!list.some((l) => l.blockedId === s.id && l.blockingId === b)) {
          list.push({ blockedId: s.id, blockingId: b, lockType: null, mode: null, object: null, waitMs: s.durationMs })
        }
      }
    }
    return list
  }, [data, sessions])
  const chains = useMemo(() => blockingChains(locks), [locks])

  const openInEditor = (s: ActivitySession) => {
    if (!s.query) return
    useEditorStore.getState().openQueryOn({ connectionId, database: withDatabases ? (s.database ?? database) : database }, s.query)
    onNavigate('sql-editor')
  }

  const canCancel = canManage && !!data?.canCancel
  const canKill = canManage && !!data?.canKill

  const toolbar = (
    <div className="flex items-center gap-2 px-1">
      <span className="text-xs text-muted-foreground">
        {paused ? t('sup.paused') : t('sup.autoRefresh', { s: REFRESH_MS / 1000 })}
        {dataUpdatedAt > 0 && <> · {t('sup.updatedAt', { time: new Date(dataUpdatedAt).toLocaleTimeString() })}</>}
      </span>
      <div className="ml-auto flex items-center gap-1">
        <Tip label={t(paused ? 'sup.resume' : 'sup.pause')}>
          <Button variant="outline" size="sm" className="h-7 w-7 p-0" onClick={() => setPaused((p) => !p)} aria-label={t(paused ? 'sup.resume' : 'sup.pause')}>
            {paused ? <Play className="h-3.5 w-3.5" /> : <Pause className="h-3.5 w-3.5" />}
          </Button>
        </Tip>
        <Tip label={t('sup.refresh')}>
          <Button variant="outline" size="sm" className="h-7 w-7 p-0" onClick={() => void refetch()} aria-label={t('sup.refresh')}>
            <RefreshCw className={cn('h-3.5 w-3.5', isFetching && 'animate-spin')} />
          </Button>
        </Tip>
      </div>
    </div>
  )

  if (data && !data.supported) {
    return (
      <div className="flex flex-col items-center justify-center gap-2 rounded-lg border border-dashed border-border-subtle py-16 text-center">
        <Activity className="h-8 w-8 text-muted-foreground opacity-30" />
        <span className="text-sm">{t('sup.unsupported', { driver: driverLabel })}</span>
        <span className="max-w-md text-xs text-muted-foreground">{t('sup.unsupportedHint')}</span>
      </div>
    )
  }

  const sessionLabel = (id: string) => {
    const s = byId.get(id)
    return (
      <span className="inline-flex items-center gap-1 rounded border border-border-subtle bg-surface-raised px-1.5 py-0.5 font-mono text-[11px]">
        {id}
        {s?.user && <span className="font-sans text-muted-foreground">{s.user}</span>}
      </span>
    )
  }

  return (
    <div className="space-y-4">
      {toolbar}
      {error && (
        <div className="rounded-lg border border-destructive/30 bg-destructive/10 px-3 py-2 text-xs text-destructive">
          {error instanceof Error ? error.message : String(error)}
        </div>
      )}

      {/* Slow queries */}
      <Section
        icon={<Timer className="h-4 w-4" />}
        title={t('sup.slow')}
        count={slow.length}
        right={
          <label className="flex items-center gap-2 text-xs text-muted-foreground">
            {t('sup.threshold')}
            <Select value={threshold} onValueChange={(v) => setThreshold(Number(v))} className="h-7 w-24 text-xs" aria-label={t('sup.threshold')}>
              {THRESHOLDS.map((ms) => <option key={ms} value={ms}>{`≥ ${formatDuration(ms)}`}</option>)}
            </Select>
          </label>
        }
      >
        {slow.length === 0 ? (
          <p className="px-3 py-4 text-center text-xs text-muted-foreground">{t('sup.noSlow', { threshold: formatDuration(threshold) })}</p>
        ) : (
          <ul className="divide-y divide-border-subtle">
            {slow.map((s) => (
              <li key={s.id} className="flex items-start gap-3 px-3 py-2">
                <span className={cn('mt-px w-20 flex-shrink-0 text-right font-mono text-xs font-semibold tabular-nums', (s.durationMs ?? 0) >= 60_000 ? 'text-destructive' : 'text-amber-500')}>
                  {formatDuration(s.durationMs)}
                </span>
                <div className="min-w-0 flex-1 space-y-0.5">
                  <div className="flex items-center gap-2 text-[11px] text-muted-foreground">
                    <span className="font-mono">{s.id}</span>
                    {s.user && <span>{s.user}</span>}
                    {s.database && <span className="font-mono">{s.database}</span>}
                    {s.wait && <span className="truncate">· {s.wait}</span>}
                  </div>
                  <QueryText sql={s.query} onOpen={() => openInEditor(s)} />
                </div>
                <SessionActions session={s} canCancel={canCancel} canKill={canKill} onAction={setPending} />
              </li>
            ))}
          </ul>
        )}
      </Section>

      {/* Locks */}
      <Section icon={<Lock className="h-4 w-4" />} title={t('sup.locks')} count={chains.length}>
        {chains.length === 0 ? (
          <p className="px-3 py-4 text-center text-xs text-muted-foreground">
            {data?.locksError ? t('sup.locksError', { error: data.locksError }) : t('sup.noLocks')}
          </p>
        ) : (
          <ul className="divide-y divide-border-subtle">
            {chains.map((chain) => {
              const root = byId.get(chain[0]!)
              return (
                <li key={chain.join('>')} className="space-y-1.5 px-3 py-2">
                  <div className="flex flex-wrap items-center gap-1.5 text-xs">
                    {chain.map((id, i) => {
                      const lock = i > 0 ? locks.find((l) => l.blockedId === id && l.blockingId === chain[i - 1]) : undefined
                      return (
                        <span key={id} className="inline-flex items-center gap-1.5">
                          {i > 0 && (
                            <span className="inline-flex items-center gap-1 text-[10px] text-muted-foreground">
                              <span>{t('sup.blocks')}</span>
                              {(lock?.mode || lock?.object) && <span className="font-mono">({[lock.mode, lock.object].filter(Boolean).join(' · ')})</span>}
                              {lock?.waitMs != null && <span className="tabular-nums">{formatDuration(lock.waitMs)}</span>}
                              <ChevronRight className="h-3 w-3" />
                            </span>
                          )}
                          {sessionLabel(id)}
                        </span>
                      )
                    })}
                    {root && <div className="ml-auto"><SessionActions session={root} canCancel={canCancel} canKill={canKill} onAction={setPending} /></div>}
                  </div>
                  {root?.query && <QueryText sql={root.query} onOpen={() => openInEditor(root)} />}
                </li>
              )
            })}
          </ul>
        )}
      </Section>

      {/* Sessions */}
      <Section
        icon={<Users className="h-4 w-4" />}
        title={t('sup.sessions')}
        count={shown.length}
        right={<>
          <div className="relative">
            <Search className="pointer-events-none absolute left-2 top-1/2 h-3 w-3 -translate-y-1/2 text-muted-foreground" />
            <Input value={filter} onChange={(e) => setFilter(e.target.value)} placeholder={t('sup.filter')} className="h-7 w-56 pl-6 text-xs" />
          </div>
          {database && (
            <label className="flex items-center gap-1.5 text-xs text-muted-foreground">
              <Switch checked={thisDbOnly} onCheckedChange={setThisDbOnly} className="scale-75" />
              {t('sup.thisDbOnly')}
            </label>
          )}
          <label className="flex items-center gap-1.5 text-xs text-muted-foreground">
            <Switch checked={activeOnly} onCheckedChange={setActiveOnly} className="scale-75" />
            {t('sup.activeOnly')}
          </label>
        </>}
      >
        {shown.length === 0 ? (
          <p className="px-3 py-4 text-center text-xs text-muted-foreground">{data ? t('sup.noSessions') : '…'}</p>
        ) : (
          <div className="overflow-x-auto">
            <table className="w-full table-fixed text-xs">
              <thead className="text-left text-[10px] uppercase tracking-wide text-muted-foreground">
                <tr className="border-b border-border-subtle">
                  <th className="w-20 px-3 py-1.5 font-medium">{t('sup.col.id')}</th>
                  <th className="w-28 px-2 py-1.5 font-medium">{t('sup.col.user')}</th>
                  <th className="w-28 px-2 py-1.5 font-medium">{t('sup.col.database')}</th>
                  <th className="w-36 px-2 py-1.5 font-medium">{t('sup.col.client')}</th>
                  <th className="w-32 px-2 py-1.5 font-medium">{t('sup.col.state')}</th>
                  <th className="w-20 px-2 py-1.5 text-right font-medium">{t('sup.col.duration')}</th>
                  <th className="px-2 py-1.5 font-medium">{t('sup.col.query')}</th>
                  <th className="w-16 px-3 py-1.5" />
                </tr>
              </thead>
              <tbody className="divide-y divide-border-subtle">
                {shown.map((s) => (
                  <tr key={s.id} className={cn('align-top', s.blockedBy.length > 0 && 'bg-amber-500/5')}>
                    <td className="px-3 py-1.5 font-mono">
                      <Tip label={t('sup.connectedSince', { time: sinceLabel(s.startedAt) })}><span>{s.id}</span></Tip>
                    </td>
                    <td className="truncate px-2 py-1.5">{s.user ?? '—'}</td>
                    <td className="truncate px-2 py-1.5 font-mono">{s.database ?? '—'}</td>
                    <td className="px-2 py-1.5">
                      <div className="truncate">{s.application ?? '—'}</div>
                      {s.client && <div className="truncate text-[10px] text-muted-foreground">{s.client}</div>}
                    </td>
                    <td className="px-2 py-1.5">
                      <StateBadge session={s} blocking={blockers.has(s.id)} />
                      {s.wait && <div className="mt-0.5 truncate text-[10px] text-muted-foreground">{s.wait}</div>}
                      {s.blockedBy.length > 0 && <div className="mt-0.5 text-[10px] text-amber-500">{t('sup.blockedBy', { ids: s.blockedBy.join(', ') })}</div>}
                    </td>
                    <td className="px-2 py-1.5 text-right font-mono tabular-nums">{formatDuration(s.durationMs)}</td>
                    <td className="px-2 py-1.5"><QueryText sql={s.query} onOpen={() => openInEditor(s)} /></td>
                    <td className="px-3 py-1"><SessionActions session={s} canCancel={canCancel} canKill={canKill} onAction={setPending} /></td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Section>

      <Dialog open={pending !== null} onOpenChange={(o) => { if (!o && !end.isPending) setPending(null) }}>
        <DialogContent className="sm:max-w-md bg-card border-border-subtle">
          <DialogHeader>
            <DialogTitle className="text-base">
              {pending && t(pending.action === 'cancel' ? 'sup.cancelTitle' : 'sup.killTitle', { id: pending.session.id })}
            </DialogTitle>
          </DialogHeader>
          {pending && (
            <div className="space-y-2">
              <p className="text-sm text-muted-foreground">{t(pending.action === 'cancel' ? 'sup.cancelHint' : 'sup.killHint')}</p>
              <p className="text-xs text-muted-foreground">
                {[pending.session.user, pending.session.database, pending.session.application].filter(Boolean).join(' · ')}
              </p>
              {pending.session.query && (
                <pre className="max-h-32 overflow-auto rounded border border-border-subtle bg-surface-raised p-2 font-mono text-[11px] whitespace-pre-wrap break-all">{pending.session.query}</pre>
              )}
            </div>
          )}
          <DialogFooter className="flex-col gap-2 sm:flex-col">
            <SlideToConfirm
              variant={pending?.action === 'cancel' ? 'default' : 'destructive'}
              label={t(pending?.action === 'cancel' ? 'sup.cancelSlide' : 'sup.killSlide')}
              disabled={end.isPending}
              onConfirm={() => pending && end.mutate(pending)}
            />
            <Button variant="ghost" size="sm" className="w-full" disabled={end.isPending} onClick={() => setPending(null)}>{t('common.cancel')}</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
