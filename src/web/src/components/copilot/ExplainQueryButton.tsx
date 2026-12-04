import { Sparkles } from 'lucide-react'
import { useI18n } from '@/i18n'
import { useCopilotInfo } from '@/api/settings'
import { Button } from '@/components/ui/button'
import { Tip } from '@/components/ui/tooltip'
import { useCopilotAssist } from '@/stores/copilot-assist.store'
import { useEditorStore } from '@/stores/editor.store'

/** Toolbar button: the AI explains the selection or the query under the cursor (Ctrl+Shift+E). */
export function ExplainQueryButton() {
  const { t, locale } = useI18n()
  const { data: copilotInfo } = useCopilotInfo()
  const connected = useEditorStore((s) => !!s.activeConnectionId)
  const streaming = useCopilotAssist((s) => s.explainStatus === 'streaming')
  if (!copilotInfo?.enabled || !connected) return null
  return (
    <Tip label={t('copilot.explainQuery.tooltip')}>
      <Button
        variant="ghost"
        size="sm"
        className="h-6 px-2 text-xs gap-1"
        aria-label={t('copilot.explainQuery.tooltip')}
        disabled={streaming}
        onClick={() => void useCopilotAssist.getState().explainFromEditor(locale)}
      >
        <Sparkles className="h-3 w-3" />
        <span className="hidden sm:inline">{t('copilot.explainQuery.button')}</span>
      </Button>
    </Tip>
  )
}
