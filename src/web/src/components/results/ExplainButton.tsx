import { useState } from 'react'
import { ChevronDown, Loader2, ScanSearch, AlertTriangle } from 'lucide-react'
import { useI18n } from '@/i18n'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { useEditorStore } from '@/stores/editor.store'
import { usePlanStore } from '@/stores/plan.store'
import { supportsAnalyze, supportsPlan } from '@/lib/plan'
import { cn } from '@/lib/utils'
import { Tip } from '@/components/ui/tooltip'

/** Confirmation before EXPLAIN ANALYZE: the statement is really executed. */
export function AnalyzeConfirmDialog({ open, onOpenChange, onConfirm }: {
  open: boolean
  onOpenChange: (open: boolean) => void
  onConfirm: () => void
}) {
  const { t } = useI18n()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <AlertTriangle className="h-4 w-4 text-warning" />{t('plan.analyzeConfirm.title')}
          </DialogTitle>
          <DialogDescription>{t('plan.analyzeConfirm.body')}</DialogDescription>
        </DialogHeader>
        <p className="text-xs text-text-muted">{t('plan.analyzeConfirm.rollback')}</p>
        <DialogFooter>
          <Button variant="ghost" size="sm" onClick={() => onOpenChange(false)}>{t('common.cancel')}</Button>
          <Button size="sm" onClick={() => { onOpenChange(false); onConfirm() }}>{t('plan.analyzeConfirm.run')}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

/**
 * "Explain" split button: opens the visual plan of the selection (or the
 * first statement), with "Explain with ANALYZE" for PostgreSQL / MySQL.
 * Renders nothing for drivers without a visual plan.
 */
export function ExplainButton({ variant = 'ghost', className }: { variant?: 'ghost' | 'outline' | 'default'; className?: string }) {
  const { t } = useI18n()
  const activeConnectionId = useEditorStore((s) => s.activeConnectionId)
  const activeTabId = useEditorStore((s) => s.activeTabId)
  const driver = useEditorStore((s) => (s.activeConnectionId ? s.connectionDrivers[s.activeConnectionId] : undefined))
  const entry = usePlanStore((s) => s.byTab[activeTabId])
  const explainActive = usePlanStore((s) => s.explainActive)
  const [confirm, setConfirm] = useState(false)

  if (!activeConnectionId || !supportsPlan(driver)) return null
  const running = entry?.status === 'running'
  const analyze = supportsAnalyze(driver)

  return (
    <div className={cn('flex items-center', className)}>
      <Tip label={t('plan.explainTooltip')}><Button
        variant={variant}
        size="sm"
        className={cn('h-6 px-2 text-xs gap-1', analyze && 'rounded-r-none')}
        disabled={running}
        onClick={() => void explainActive()}
      >
        {running ? <Loader2 className="h-3 w-3 animate-spin" /> : <ScanSearch className="h-3 w-3" />}
        <span className="hidden sm:inline">{t('results.explain')}</span>
      </Button></Tip>
      {analyze && (
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button variant={variant} size="sm" className="h-6 w-5 p-0 rounded-l-none border-l border-border-subtle" disabled={running}
              aria-label={t('plan.explainAnalyze')}>
              <ChevronDown className="h-3 w-3" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            <DropdownMenuItem className="gap-2 text-xs" onClick={() => void explainActive()}>
              <ScanSearch className="h-3.5 w-3.5" />{t('results.explain')}
            </DropdownMenuItem>
            <DropdownMenuItem className="gap-2 text-xs" onClick={() => setConfirm(true)}>
              <AlertTriangle className="h-3.5 w-3.5 text-warning" />{t('plan.explainAnalyze')}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      )}
      <AnalyzeConfirmDialog open={confirm} onOpenChange={setConfirm} onConfirm={() => void explainActive({ analyze: true })} />
    </div>
  )
}
