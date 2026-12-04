import { Loader2, RotateCw, Sparkles, Square } from 'lucide-react'
import { useI18n } from '@/i18n'
import { Button } from '@/components/ui/button'
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { MessageContent } from '@/components/copilot/CopilotPanel'
import { useCopilotAssist } from '@/stores/copilot-assist.store'
import { useEditorStore } from '@/stores/editor.store'

/** Side panel with the AI's explanation of a query, streamed in markdown. */
export function ExplainPanel() {
  const { t, locale } = useI18n()
  const open = useCopilotAssist((s) => s.explainOpen)
  const sql = useCopilotAssist((s) => s.explainSql)
  const text = useCopilotAssist((s) => s.explainText)
  const status = useCopilotAssist((s) => s.explainStatus)
  const error = useCopilotAssist((s) => s.explainError)
  const { explain, stopExplain, closeExplain } = useCopilotAssist.getState()

  const insertSql = (snippet: string) => {
    const store = useEditorStore.getState()
    const current = store.tabs.find((tab) => tab.id === store.activeTabId)?.sql ?? ''
    store.setSql(current ? `${current}\n\n${snippet}` : snippet)
  }

  return (
    <Sheet open={open} onOpenChange={(o) => { if (!o) closeExplain() }}>
      <SheetContent className="w-full sm:max-w-xl flex flex-col gap-3 p-5">
        <SheetHeader className="pr-6">
          <SheetTitle className="flex items-center gap-2 text-base">
            <Sparkles className="h-4 w-4 text-primary" />
            {t('copilot.explainQuery.title')}
          </SheetTitle>
          <SheetDescription asChild>
            <pre className="max-h-28 overflow-auto rounded-md border border-border-subtle bg-surface px-3 py-2 text-[11px] font-mono whitespace-pre-wrap text-text-secondary">{sql}</pre>
          </SheetDescription>
        </SheetHeader>

        <div className="flex-1 min-h-0 overflow-y-auto pr-1">
          {status === 'error' && !error && !sql && (
            <p className="text-xs text-text-muted">{t('copilot.explainQuery.empty')}</p>
          )}
          {status === 'error' && error && (
            <p className="text-xs text-destructive">{error}</p>
          )}
          {status === 'streaming' && !text && (
            <div className="flex items-center gap-2 text-xs text-text-muted">
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
              {t('copilot.explainQuery.loading')}
            </div>
          )}
          {text && <MessageContent content={text} onInsertSql={insertSql} t={t} />}
        </div>

        <div className="flex items-center justify-end gap-2 pt-1 border-t border-border-subtle">
          {status === 'streaming' ? (
            <Button variant="outline" size="sm" className="gap-1.5" onClick={stopExplain}>
              <Square className="h-3 w-3" />
              {t('copilot.stop')}
            </Button>
          ) : sql ? (
            <Button variant="outline" size="sm" className="gap-1.5" onClick={() => void explain(sql, locale)}>
              <RotateCw className="h-3 w-3" />
              {t('copilot.explainQuery.retry')}
            </Button>
          ) : null}
          <Button size="sm" onClick={closeExplain}>{t('copilot.explainQuery.close')}</Button>
        </div>
      </SheetContent>
    </Sheet>
  )
}
