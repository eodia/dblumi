import { Workflow } from 'lucide-react'
import { useI18n } from '@/i18n'
import { useEditorStore } from '@/stores/editor.store'
import { Button } from '@/components/ui/button'
import { openQueryBuilder, supportsQueryBuilder } from './store'
import { Tip } from '@/components/ui/tooltip'

/** Toolbar button opening the builder on the active connection / database. */
export function QueryBuilderButton() {
  const { t } = useI18n()
  const connectionId = useEditorStore((s) => s.activeConnectionId)
  const database = useEditorStore((s) => s.activeDatabase)
  const driver = useEditorStore((s) => (s.activeConnectionId ? s.connectionDrivers[s.activeConnectionId] : undefined))
  if (!connectionId || !supportsQueryBuilder(driver)) return null
  return (
    <Tip label={t('qb.title')}><Button
      variant="ghost"
      size="sm"
      className="h-6 px-2 text-xs gap-1"
      onClick={() => openQueryBuilder({ connectionId, database })}
    >
      <Workflow className="h-3 w-3" />
      <span className="hidden lg:inline">{t('qb.short')}</span>
    </Button></Tip>
  )
}
