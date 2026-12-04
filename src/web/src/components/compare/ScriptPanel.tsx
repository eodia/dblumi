import { useMemo, useState } from 'react'
import { toast } from 'sonner'
import { AlertTriangle, Copy, Download, Info, Play, ShieldAlert, SquareTerminal } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Segmented } from '@/components/ui/segmented'
import { Tip } from '@/components/ui/tooltip'
import { SqlHighlight } from '@/components/copilot/SqlHighlight'
import type { CompareRisk, CompareStatement } from '@/api/compare'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { defaultSelection, downloadText, sqlFileName, toSqlScript } from './migration'

const RISK_STYLE: Record<CompareRisk['level'], string> = {
  danger: 'bg-destructive/15 text-destructive border-destructive/30',
  warning: 'bg-warning/15 text-warning border-warning/30',
  info: 'bg-primary/10 text-primary border-primary/30',
}

/** A risk level as a small badge, its message as the tooltip. */
export function RiskBadge({ risk }: { risk: CompareRisk }) {
  const { t } = useI18n()
  const Icon = risk.level === 'danger' ? ShieldAlert : risk.level === 'warning' ? AlertTriangle : Info
  return (
    <Tip label={risk.message}>
      <span className={cn('inline-flex items-center gap-1 rounded border px-1.5 py-px text-[10px] font-medium shrink-0', RISK_STYLE[risk.level])}>
        <Icon className="h-3 w-3" />
        {t(`compare.apply.risk.${risk.level}`)}
      </span>
    </Tip>
  )
}

export const kindLabel = (kind: string) => kind.replace(/_/g, ' ')

/**
 * The generated script: its statements (checkable, with their risks) or its
 * full text, and the actions on the checked ones.
 */
export function ScriptPanel({ script, statements, targetLabel, onOpen, onExecute }: {
  script: string
  statements: CompareStatement[]
  /** Names the export file. */
  targetLabel: string
  onOpen: (sql: string) => void
  /** Absent when the user may not run anything on the target. */
  onExecute?: ((statements: CompareStatement[]) => void) | undefined
}) {
  const { t } = useI18n()
  const [view, setView] = useState<'statements' | 'text'>('statements')
  const [selected, setSelected] = useState<Set<string>>(() => defaultSelection(statements))
  const executable = useMemo(() => statements.filter((s) => !s.commented), [statements])
  const chosen = useMemo(() => statements.filter((s) => !s.commented && selected.has(s.id)), [statements, selected])
  const all = chosen.length === executable.length
  // Everything checked: the text as generated (with its comments), else only the checked statements.
  const chosenText = all ? script : toSqlScript(chosen)

  const toggle = (id: string) => {
    const next = new Set(selected)
    if (next.has(id)) next.delete(id)
    else next.add(id)
    setSelected(next)
  }
  const copy = () => {
    void navigator.clipboard?.writeText(chosenText).then(() => toast.success(t('compare.copied')))
  }
  const exportSql = () => downloadText(sqlFileName(targetLabel), chosenText)
  const nothing = chosen.length === 0

  return (
    <div className="flex flex-col h-full min-h-0">
      <div className="flex items-center gap-2 pb-2 flex-wrap">
        <Segmented
          items={[
            { value: 'statements', label: t('compare.apply.statementsView', { count: statements.length }) },
            { value: 'text', label: t('compare.apply.textView') },
          ]}
          value={view}
          onChange={setView}
        />
        <p className="text-[11px] text-text-muted flex-1 min-w-[12rem]">
          {view === 'statements' ? t('compare.apply.selectedCount', { selected: chosen.length, count: executable.length }) : t('compare.scriptHint')}
        </p>
        <Button size="sm" variant="outline" className="h-7 text-xs gap-1.5" onClick={copy} disabled={nothing}>
          <Copy className="h-3 w-3" />
          {t('compare.copy')}
        </Button>
        <Button size="sm" variant="outline" className="h-7 text-xs gap-1.5" onClick={exportSql} disabled={nothing}>
          <Download className="h-3 w-3" />
          {t('compare.apply.export')}
        </Button>
        <Button size="sm" variant="outline" className="h-7 text-xs gap-1.5" onClick={() => onOpen(chosenText)} disabled={nothing}>
          <SquareTerminal className="h-3 w-3" />
          {t('compare.openInEditor')}
        </Button>
        {onExecute && (
          <Button size="sm" className="h-7 text-xs gap-1.5" onClick={() => onExecute(chosen)} disabled={nothing}>
            <Play className="h-3 w-3" />
            {t('compare.apply.execute')}
          </Button>
        )}
      </div>
      {view === 'text' ? (
        <pre className="flex-1 min-h-0 overflow-auto rounded-md border border-border bg-[#1e1e1e] p-3 whitespace-pre">
          <SqlHighlight code={script} />
        </pre>
      ) : (
        <div className="flex-1 min-h-0 overflow-auto rounded-md border border-border">
          {statements.length === 0 && <p className="p-3 text-xs text-text-muted">{t('compare.apply.noStatements')}</p>}
          {executable.length > 1 && (
            <div className="flex items-center gap-2 px-2 py-1 border-b border-border text-[11px] sticky top-0 bg-background z-10">
              <button onClick={() => setSelected(new Set(executable.map((s) => s.id)))} className="text-primary hover:underline">{t('compare.selectAll')}</button>
              <button onClick={() => setSelected(new Set())} className="text-text-muted hover:underline">{t('compare.deselectAll')}</button>
            </div>
          )}
          {statements.map((s, i) => (
            <label
              key={s.id}
              className={cn(
                'flex items-start gap-2 px-2 py-1.5 border-b border-border/60 last:border-b-0',
                s.commented ? 'opacity-50 cursor-not-allowed' : 'cursor-pointer hover:bg-surface-raised/50',
              )}
            >
              <Checkbox className="mt-0.5" checked={!s.commented && selected.has(s.id)} disabled={s.commented} onCheckedChange={() => toggle(s.id)} />
              <span className="text-[10px] text-text-muted tabular-nums w-7 shrink-0 pt-0.5 text-right">{i + 1}</span>
              <div className="flex flex-col gap-1 min-w-0 flex-1">
                <div className="flex items-center gap-1.5 flex-wrap">
                  <span className="rounded bg-surface-raised px-1.5 py-px text-[10px] font-medium text-muted-foreground">{kindLabel(s.kind)}</span>
                  {s.object && <span className="font-mono text-[11px] truncate">{s.object}</span>}
                  {s.commented && (
                    <Tip label={t('compare.apply.commentedHint')}>
                      <span className="text-[10px] italic text-text-muted">{t('compare.apply.commented')}</span>
                    </Tip>
                  )}
                  {s.risk && <RiskBadge risk={s.risk} />}
                </div>
                <pre className="text-[11px] whitespace-pre-wrap break-all max-h-40 overflow-auto rounded bg-[#1e1e1e] px-2 py-1">
                  <SqlHighlight code={s.sql} />
                </pre>
              </div>
            </label>
          ))}
        </div>
      )}
    </div>
  )
}
