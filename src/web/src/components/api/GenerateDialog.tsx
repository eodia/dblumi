import { useState } from 'react'
import { Loader2, Sparkles } from 'lucide-react'
import { generateRequest } from '@/api/api-client'
import { normalizeRequestSpec } from '@/lib/api-client/types'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { useI18n } from '@/i18n'
import { useEditorStore } from '@/stores/editor.store'
import { closeApiDialog } from './api.store'
import { errorMessage } from './common'

export function GenerateDialog({ collectionId, tabId }: { collectionId: string; tabId: string | null }) {
  const { t, locale } = useI18n()
  const [prompt, setPrompt] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')

  const run = async () => {
    if (!prompt.trim()) return
    setBusy(true)
    setError('')
    try {
      const res = await generateRequest(collectionId, prompt.trim(), locale === 'fr' ? 'fr' : 'en')
      const spec = normalizeRequestSpec(res.spec)
      const name = res.name || t('api.newRequest')
      const store = useEditorStore.getState()
      const tab = tabId ? store.tabs.find((x) => x.id === tabId) : undefined
      if (tab?.api) store.updateApiTab(tab.id, { spec, dirty: true, ...(tab.api.requestId ? {} : { name }) })
      else store.openApiDraft(collectionId, { name, spec })
      closeApiDialog()
    } catch (e) {
      setError(errorMessage(e))
    } finally {
      setBusy(false)
    }
  }

  return (
    <Dialog open onOpenChange={(o) => { if (!o && !busy) closeApiDialog() }}>
      <DialogContent className="sm:max-w-[560px] flex flex-col gap-3">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2 text-base"><Sparkles className="h-4 w-4 text-primary" />{t('api.generate')}</DialogTitle>
        </DialogHeader>
        <p className="text-xs text-text-muted">{tabId ? t('api.gen.hintTab') : t('api.gen.hint')}</p>
        <textarea
          autoFocus
          className="h-32 w-full resize-none rounded-md border border-border bg-transparent p-2 text-xs outline-none focus:border-primary"
          placeholder={t('api.gen.placeholder')}
          value={prompt}
          onChange={(e) => setPrompt(e.target.value)}
          onKeyDown={(e) => { if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) { e.preventDefault(); void run() } }}
        />
        {error && <p className="text-xs text-destructive">{error}</p>}
        <div className="flex justify-end gap-2">
          <Button variant="ghost" size="sm" className="h-8" disabled={busy} onClick={closeApiDialog}>{t('common.cancel')}</Button>
          <Button size="sm" className="h-8 gap-1.5" disabled={busy || !prompt.trim()} onClick={() => void run()}>
            {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Sparkles className="h-3.5 w-3.5" />}{t('api.gen.run')}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  )
}
