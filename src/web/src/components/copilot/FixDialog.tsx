import { Play, Wand2 } from 'lucide-react'
import { useI18n } from '@/i18n'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { TimelineDiffView } from '@/components/saved-queries/TimelineDiffView'

export type FixProposal = { original: string; sql: string; explanation: string }

/** Diff between the statement that failed and the AI's correction, to apply or dismiss. */
export function FixDialog({
  proposal,
  onClose,
  onApply,
}: {
  proposal: FixProposal | null
  onClose: () => void
  onApply: (run: boolean) => void
}) {
  const { t } = useI18n()
  const same = !!proposal && proposal.original.trim() === proposal.sql.trim()
  return (
    <Dialog open={!!proposal} onOpenChange={(open) => { if (!open) onClose() }}>
      <DialogContent className="max-w-3xl">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <Wand2 className="h-4 w-4 text-primary" />
            {t('copilot.fix.title')}
          </DialogTitle>
          <DialogDescription>{proposal?.explanation || t('copilot.fix.legend')}</DialogDescription>
        </DialogHeader>
        {proposal && (
          <div className="flex flex-col gap-2 min-w-0">
            <div className="h-[min(50vh,360px)] rounded-md border border-border-subtle overflow-hidden">
              <TimelineDiffView original={proposal.original} modified={proposal.sql} />
            </div>
            <p className="text-[11px] text-text-muted">{same ? t('copilot.fix.same') : t('copilot.fix.legend')}</p>
          </div>
        )}
        <DialogFooter className="gap-2">
          <Button variant="ghost" onClick={onClose}>{t('common.cancel')}</Button>
          <Button variant="outline" disabled={same} onClick={() => onApply(false)}>{t('copilot.fix.apply')}</Button>
          <Button disabled={same} onClick={() => onApply(true)} className="gap-1.5">
            <Play className="h-3.5 w-3.5" />
            {t('copilot.fix.applyRun')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
