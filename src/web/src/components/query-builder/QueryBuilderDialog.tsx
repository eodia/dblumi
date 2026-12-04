import { useEffect, useMemo, useRef, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { Copy, ListOrdered, Loader2, Play, SquarePen, Waypoints, Workflow } from 'lucide-react'
import { schemaQuery, type SchemaTable } from '@/api/connections'
import { useI18n } from '@/i18n'
import { cn, copyText, uuid } from '@/lib/utils'
import { useEditorStore } from '@/stores/editor.store'
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { SqlHighlight } from '@/components/copilot/SqlHighlight'
import { buildSql, emptyModel, joinTypesFor, type QueryModel } from './sql-builder'
import { addJoin, emptyNotebook, suggestCondition, toModel, withSource, type Notebook } from './notebook'
import { QbNotebook } from './QbNotebook'
import { QbVisual } from './QbVisual'
import { useQueryBuilderStore, type QueryBuilderTarget } from './store'
import { Tip } from '@/components/ui/tooltip'

const EMPTY: SchemaTable[] = []
const MODE_KEY = 'dblumi-qb-mode'
type Mode = 'steps' | 'visual'

/** Mounted once in the app shell; renders the builder while a target is open. */
export function QueryBuilderHost() {
  const target = useQueryBuilderStore((s) => s.target)
  const session = useQueryBuilderStore((s) => s.session)
  const close = useQueryBuilderStore((s) => s.close)
  if (!target) return null
  return <QueryBuilderDialog key={session} target={target} onClose={close} />
}

function QueryBuilderDialog({ target, onClose }: { target: QueryBuilderTarget; onClose: () => void }) {
  const { t } = useI18n()
  const driver = useEditorStore((s) => s.connectionDrivers[target.connectionId])
  const { data: schema, isLoading } = useQuery({ ...schemaQuery(target.connectionId, target.database), staleTime: 5 * 60_000, retry: 1 })
  const all = schema?.tables ?? EMPTY
  const [nb, setNb] = useState<Notebook>(emptyNotebook)
  // Each mode keeps its own query: a drawing doesn't always fit in steps.
  const [visual, setVisual] = useState<QueryModel>(emptyModel)
  const [mode, setModeState] = useState<Mode>(() => (localStorage.getItem(MODE_KEY) === 'visual' ? 'visual' : 'steps'))
  const setMode = (next: Mode) => {
    localStorage.setItem(MODE_KEY, next)
    // The first time, the drawing starts from the steps already chosen.
    if (next === 'visual' && visual.tables.length === 0) setVisual(toModel(nb))
    setModeState(next)
  }

  // Tables requested by the entry point, once the schema is known: the first
  // is the source, the others are joined on their foreign keys when they have one.
  const seeded = useRef(false)
  useEffect(() => {
    if (seeded.current || all.length === 0) return
    seeded.current = true
    const names = target.tables.filter((n) => all.some((tb) => tb.name === n))
    const [first, ...rest] = names
    if (!first) return
    let next = withSource(first, uuid)
    for (const name of rest) {
      const conditions = suggestCondition(all, next, name)
      if (conditions.length > 0) next = addJoin(next, name, 'INNER', conditions, uuid)
    }
    setNb(next)
    if (mode === 'visual') setVisual(toModel(next))
  }, [all, target.tables]) // eslint-disable-line react-hooks/exhaustive-deps

  const sql = useMemo(() => buildSql(driver, mode === 'visual' ? visual : toModel(nb)), [driver, mode, visual, nb])

  const openInEditor = (run: boolean) => {
    if (!sql) return
    useEditorStore.getState().openQueryOn({ connectionId: target.connectionId, database: target.database }, sql)
    onClose()
    if (run) setTimeout(() => void useEditorStore.getState().executeQuery(), 0)
  }

  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose() }}>
      <DialogContent
        className="flex h-[90vh] w-[min(1400px,96vw)] max-w-[96vw] flex-col gap-0 overflow-hidden border-border-subtle bg-card p-0 sm:max-w-[96vw]"
        onInteractOutside={(e) => e.preventDefault()} onOpenAutoFocus={(e) => e.preventDefault()}
        aria-describedby={undefined}
      >
        <div className="flex items-center gap-2 border-b border-border-subtle px-4 py-2.5 pr-12">
          <Workflow className="h-4 w-4 text-primary" />
          <DialogTitle className="text-sm font-semibold">{t('qb.title')}</DialogTitle>
          {target.database && <span className="rounded bg-surface-raised px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">{target.database}</span>}
          <span className="min-w-0 flex-1 truncate text-[11px] text-muted-foreground">{mode === 'visual' ? t('qb.visualHint') : t('qb.hint')}</span>
          <div role="tablist" className="flex flex-shrink-0 items-center rounded-md border border-border-subtle bg-surface p-0.5">
            {([['steps', ListOrdered, t('qb.modeSteps')], ['visual', Waypoints, t('qb.modeVisual')]] as const).map(([id, Icon, label]) => (
              <button
                key={id}
                type="button"
                role="tab"
                aria-selected={mode === id}
                onClick={() => setMode(id)}
                className={cn(
                  'inline-flex h-6 items-center gap-1.5 rounded px-2.5 text-[11px] font-medium transition-colors',
                  mode === id ? 'bg-surface-raised text-foreground shadow-sm' : 'text-muted-foreground hover:text-foreground',
                )}
              >
                <Icon className="h-3.5 w-3.5" />
                {label}
              </button>
            ))}
          </div>
        </div>

        <div className="flex min-h-0 flex-1">
          {mode === 'visual' ? (
            <div className="min-w-0 flex-1">
              <QbVisual model={visual} setModel={setVisual} schema={all} isLoading={isLoading} joinTypes={joinTypesFor(driver)} />
            </div>
          ) : (
            <div className="min-w-0 flex-1 overflow-y-auto p-4">
              {isLoading ? (
                <div className="flex justify-center p-8"><Loader2 className="h-5 w-5 animate-spin text-muted-foreground" /></div>
              ) : (
                <QbNotebook nb={nb} onChange={setNb} schema={all} joinTypes={joinTypesFor(driver)} />
              )}
            </div>
          )}

          <div className={cn('flex min-w-[280px] flex-col border-l border-border-subtle bg-surface/40', mode === 'visual' ? 'w-[30%]' : 'w-[38%]')}>
            <div className="flex items-center justify-between border-b border-border-subtle px-3 py-1.5">
              <span className="text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">SQL</span>
              <Tip label={t('erd.copySql')}><button type="button" disabled={!sql} onClick={() => void copyText(sql)} className="inline-flex items-center gap-1 text-[10px] text-muted-foreground hover:text-foreground disabled:opacity-40">
                <Copy className="h-3 w-3" />
                {t('erd.copySql')}
              </button></Tip>
            </div>
            {sql ? (
              <pre className="m-2 min-h-0 flex-1 overflow-auto whitespace-pre-wrap break-words rounded-md border border-border bg-[#1e1e1e] p-3 leading-relaxed">
                <SqlHighlight code={sql} />
              </pre>
            ) : (
              <p className="p-3 text-[11px] text-muted-foreground">{t('qb.sqlEmpty')}</p>
            )}
          </div>
        </div>

        <div className="flex items-center justify-end gap-2 border-t border-border-subtle px-4 py-2.5">
          <Button variant="ghost" size="sm" className="h-8 text-xs" onClick={onClose}>{t('common.cancel')}</Button>
          <Button variant="outline" size="sm" className="h-8 gap-1.5 text-xs" disabled={!sql} onClick={() => openInEditor(false)}>
            <SquarePen className="h-3.5 w-3.5" />
            {t('qb.openInEditor')}
          </Button>
          <Button size="sm" className="h-8 gap-1.5 text-xs" disabled={!sql} onClick={() => openInEditor(true)}>
            <Play className="h-3.5 w-3.5" />
            {t('qb.execute')}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  )
}