import { useMemo, useState } from 'react'
import { AlertCircle, CheckCircle2, CircleSlash, FlaskConical, Loader2, Play, RefreshCw, XCircle } from 'lucide-react'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Select } from '@/components/ui/select'
import { SqlHighlight } from '@/components/copilot/SqlHighlight'
import { envBadgeStyle } from '@/components/connections/ConnectionModal'
import { compareApi, TRANSACTIONAL_DRIVERS, type ApplyMode, type ApplyResult, type CompareSide, type CompareStatement } from '@/api/compare'
import type { Connection } from '@/api/connections'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { countByKind, hasDanger, risky } from './migration'
import { kindLabel, RiskBadge } from './ScriptPanel'

const errorMessage = (e: unknown) => (e instanceof Error ? e.message : String(e))

/**
 * Runs the checked statements of a comparison on its target: summary, risks
 * to acknowledge, mode, production confirmation, then the result of each
 * statement and a new comparison.
 */
export function MigrationDialog({ open, onOpenChange, connection, side, statements, onRecompare }: {
  open: boolean
  onOpenChange: (open: boolean) => void
  connection: Connection
  side: CompareSide
  statements: CompareStatement[]
  onRecompare: () => void
}) {
  const { t } = useI18n()
  const transactional = TRANSACTIONAL_DRIVERS.includes(connection.driver)
  const [mode, setMode] = useState<'transaction' | 'sequential'>(transactional ? 'transaction' : 'sequential')
  const [acknowledged, setAcknowledged] = useState(false)
  const [confirm, setConfirm] = useState('')
  const [running, setRunning] = useState<ApplyMode | null>(null)
  const [result, setResult] = useState<ApplyResult | null>(null)
  const [error, setError] = useState('')

  const isProd = connection.environment?.toLowerCase() === 'prod'
  const database = side.database || connection.database || ''
  const expected = database || connection.name
  const kinds = useMemo(() => countByKind(statements), [statements])
  const risks = useMemo(() => risky(statements), [statements])
  const danger = hasDanger(statements)
  const blocked = (danger && !acknowledged) || (isProd && confirm.trim() !== expected && confirm.trim() !== connection.name)
  const applied = !!result && result.mode !== 'dry_run' && result.committed

  const run = async (m: ApplyMode) => {
    setRunning(m)
    setError('')
    setResult(null)
    try {
      setResult(await compareApi.apply(side, statements.map((s) => s.sql), m, isProd ? confirm.trim() : undefined))
    } catch (e) {
      setError(errorMessage(e))
    } finally {
      setRunning(null)
    }
  }

  const byIndex = new Map(result?.results.map((r) => [r.index, r]) ?? [])

  return (
    <Dialog open={open} onOpenChange={(v) => { if (!running) onOpenChange(v) }}>
      <DialogContent className="sm:max-w-[860px] max-h-[88vh] flex flex-col gap-3">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <Play className="h-4 w-4" />
            {t('compare.apply.title')}
          </DialogTitle>
        </DialogHeader>

        <div className="flex items-center gap-2 text-xs flex-wrap">
          <span className="text-text-muted">{t('compare.target')} :</span>
          <span className="font-medium">{connection.name}</span>
          {database && <span className="font-mono text-text-muted">{database}</span>}
          {side.schema && <span className="font-mono text-text-muted">· {side.schema}</span>}
          {connection.environment && (
            <span className={cn('rounded border px-1.5 py-px text-[10px] font-medium uppercase', envBadgeStyle(connection.environment))}>{connection.environment}</span>
          )}
        </div>

        <div className="flex items-center gap-1.5 flex-wrap text-[11px]">
          <span className="font-medium">{t('compare.apply.summary', { count: statements.length })}</span>
          {kinds.map(([kind, n]) => (
            <span key={kind} className="rounded bg-surface-raised px-1.5 py-px text-muted-foreground">{kindLabel(kind)} × {n}</span>
          ))}
        </div>

        {risks.length > 0 && (
          <div className="rounded-md border border-border p-2 flex flex-col gap-1 max-h-36 overflow-auto">
            <span className="text-[11px] font-medium">{t('compare.apply.risks', { count: risks.length })}</span>
            {risks.map((s) => (
              <div key={s.id} className="flex items-start gap-2 text-[11px]">
                <RiskBadge risk={s.risk!} />
                <span className="font-mono shrink-0">{s.object}</span>
                <span className="text-text-muted">{s.risk!.message}</span>
              </div>
            ))}
          </div>
        )}
        {danger && (
          <label className="flex items-center gap-2 text-xs text-destructive cursor-pointer">
            <Checkbox checked={acknowledged} onCheckedChange={(v) => setAcknowledged(v === true)} />
            {t('compare.apply.acknowledge')}
          </label>
        )}

        <div className="flex items-center gap-3 flex-wrap">
          <label className="flex items-center gap-2 text-xs">
            {t('compare.apply.mode')}
            <Select value={mode} onValueChange={(v) => setMode(v as 'transaction' | 'sequential')} className="h-7 w-56 text-xs" aria-label={t('compare.apply.mode')}>
              {transactional && <option value="transaction">{t('compare.apply.mode.transaction')}</option>}
              <option value="sequential">{t('compare.apply.mode.sequential')}</option>
            </Select>
          </label>
          <p className="text-[11px] text-text-muted flex-1 min-w-[14rem]">
            {mode === 'transaction' ? t('compare.apply.mode.transactionHint') : transactional ? t('compare.apply.mode.sequentialHint') : t('compare.apply.mode.noTransactionHint')}
          </p>
        </div>
        <p className="text-[11px] text-text-muted">{t('compare.apply.backupHint')}</p>

        {isProd && (
          <label className="flex flex-col gap-1 text-xs">
            <span className="text-destructive font-medium">{t('compare.apply.prodConfirm', { name: expected })}</span>
            <Input value={confirm} onChange={(e) => setConfirm(e.target.value)} className="h-7 text-xs font-mono w-72" placeholder={expected} />
          </label>
        )}

        {error && <p className="text-xs text-destructive flex items-center gap-1.5"><AlertCircle className="h-3.5 w-3.5 shrink-0" />{error}</p>}

        {result && (
          <div className={cn(
            'rounded-md border px-3 py-2 text-xs flex items-center gap-2',
            result.stoppedAt !== undefined ? 'border-destructive/40 bg-destructive/10 text-destructive' : 'border-success/40 bg-success/10 text-success',
          )}>
            {result.stoppedAt !== undefined ? <XCircle className="h-4 w-4 shrink-0" /> : <CheckCircle2 className="h-4 w-4 shrink-0" />}
            <span>
              {result.stoppedAt !== undefined
                ? t(result.rolledBack ? 'compare.apply.failedRolledBack' : 'compare.apply.failedPartial', {
                  index: result.stoppedAt + 1,
                  applied: result.results.filter((r) => r.ok).length,
                })
                : result.mode === 'dry_run'
                  ? t('compare.apply.dryRunOk', { count: result.results.length })
                  : t('compare.apply.done', { count: result.results.length })}
              {' '}<span className="text-text-muted">({result.durationMs} ms)</span>
            </span>
          </div>
        )}

        {result && (
          <div className="flex-1 min-h-0 overflow-auto rounded-md border border-border">
            {statements.map((s, i) => {
              const r = byIndex.get(i)
              const failed = r && !r.ok
              return (
                <div key={s.id} className={cn('flex items-start gap-2 px-2 py-1.5 border-b border-border/60 last:border-b-0 text-[11px]', failed && 'bg-destructive/10')}>
                  <span className="pt-0.5 shrink-0">
                    {!r ? <CircleSlash className="h-3.5 w-3.5 text-text-muted" /> : r.ok ? <CheckCircle2 className="h-3.5 w-3.5 text-success" /> : <XCircle className="h-3.5 w-3.5 text-destructive" />}
                  </span>
                  <span className="text-text-muted tabular-nums w-7 shrink-0 text-right pt-0.5">{i + 1}</span>
                  <div className="flex flex-col gap-1 min-w-0 flex-1">
                    <div className="flex items-center gap-2">
                      <span className="rounded bg-surface-raised px-1.5 py-px text-[10px] text-muted-foreground">{kindLabel(s.kind)}</span>
                      <span className="font-mono truncate">{s.object}</span>
                      <span className="ml-auto text-text-muted shrink-0">
                        {r ? `${r.durationMs} ms${r.rowsAffected ? ` · ${t('compare.apply.rows', { count: r.rowsAffected })}` : ''}` : t('compare.apply.notRun')}
                      </span>
                    </div>
                    {failed && (
                      <>
                        <pre className="whitespace-pre-wrap break-all max-h-32 overflow-auto rounded bg-[#1e1e1e] px-2 py-1"><SqlHighlight code={s.sql} /></pre>
                        <p className="text-destructive whitespace-pre-wrap">{r.error}</p>
                      </>
                    )}
                  </div>
                </div>
              )
            })}
          </div>
        )}

        <div className="flex items-center gap-2 justify-end pt-1">
          {applied || (result && result.stoppedAt !== undefined && result.committed) ? (
            <Button size="sm" className="h-8 gap-1.5" onClick={onRecompare}>
              <RefreshCw className="h-3.5 w-3.5" />
              {t('compare.apply.recompare')}
            </Button>
          ) : null}
          <Button size="sm" variant="ghost" className="h-8" disabled={!!running} onClick={() => onOpenChange(false)}>
            {t('compare.apply.close')}
          </Button>
          {transactional && (
            <Button size="sm" variant="outline" className="h-8 gap-1.5" disabled={!!running || blocked || statements.length === 0} onClick={() => void run('dry_run')}>
              {running === 'dry_run' ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <FlaskConical className="h-3.5 w-3.5" />}
              {t('compare.apply.dryRun')}
            </Button>
          )}
          {!applied && (
            <Button
              size="sm"
              variant={isProd || danger ? 'destructive' : 'default'}
              className="h-8 gap-1.5"
              disabled={!!running || blocked || statements.length === 0}
              onClick={() => void run(mode)}
            >
              {running && running !== 'dry_run' ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />}
              {running && running !== 'dry_run' ? t('compare.apply.running') : t('compare.apply.run', { count: statements.length })}
            </Button>
          )}
        </div>
      </DialogContent>
    </Dialog>
  )
}
