import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { History, Loader2, Trash2 } from 'lucide-react'
import { clearHistory, getHistory } from '@/api/api-client'
import { defaultRequestSpec, type ApiHistoryEntry } from '@/lib/api-client/types'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { useEditorStore } from '@/stores/editor.store'
import { closeApiDialog, unwrap, useCollection } from './api.store'
import { formatBytes, MethodBadge, statusClass } from './common'
import { Tip } from '@/components/ui/tooltip'

export function HistoryDialog({ collectionId }: { collectionId: string }) {
  const { t, locale } = useI18n()
  const qc = useQueryClient()
  const { data: detail } = useCollection(collectionId)
  const { data, isLoading } = useQuery({
    queryKey: ['api-history', collectionId],
    queryFn: async () => unwrap<ApiHistoryEntry[]>(await getHistory(collectionId, 200), 'history'),
  })
  const clear = useMutation({
    mutationFn: () => clearHistory(collectionId),
    onSuccess: () => qc.invalidateQueries({ queryKey: ['api-history', collectionId] }),
  })

  const open = (h: ApiHistoryEntry) => {
    const store = useEditorStore.getState()
    const saved = h.requestId ? detail?.requests.find((r) => r.id === h.requestId) : undefined
    if (saved) store.openApiRequest(collectionId, { id: saved.id, name: saved.name, folderId: saved.folderId, spec: saved.spec })
    else store.openApiDraft(collectionId, { name: h.name || `${h.method} ${h.url}`, spec: { ...defaultRequestSpec(), method: h.method, url: h.url } })
    closeApiDialog()
  }

  const fmt = new Intl.DateTimeFormat(locale === 'fr' ? 'fr-FR' : 'en-US', { dateStyle: 'short', timeStyle: 'medium' })
  const list = data ?? []

  return (
    <Dialog open onOpenChange={(o) => { if (!o) closeApiDialog() }}>
      <DialogContent className="sm:max-w-[820px] h-[70vh] flex flex-col gap-3">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2 text-base"><History className="h-4 w-4" />{t('api.history.title', { name: detail?.collection.name ?? '' })}</DialogTitle>
        </DialogHeader>
        <p className="text-xs text-text-muted">{t('api.history.hint')}</p>
        <div className="min-h-0 flex-1 overflow-y-auto rounded-md border border-border">
          {isLoading && <Loader2 className="m-3 h-4 w-4 animate-spin" />}
          {!isLoading && list.length === 0 && <p className="p-3 text-xs text-text-muted">{t('api.history.empty')}</p>}
          {list.map((h) => (
            <button key={h.id} className="flex w-full items-center gap-2 border-b border-border px-2 py-1.5 text-left text-xs last:border-b-0 hover:bg-surface-raised" onClick={() => open(h)}>
              <MethodBadge method={h.method} />
              <span className="min-w-0 flex-1">
                <span className="block truncate">{h.name || h.url}</span>
                {h.name && <span className="block truncate font-mono text-[10px] text-text-muted">{h.url}</span>}
              </span>
              <Tip label={h.error ?? undefined}><span className={cn('rounded px-1.5 py-0.5 text-[10px] font-medium', statusClass(h.status, h.error))}>{h.error ? t('api.resp.error') : h.status}</span></Tip>
              <span className="w-14 text-right text-text-muted">{h.durationMs} ms</span>
              <span className="w-16 text-right text-text-muted">{formatBytes(h.sizeBytes)}</span>
              <span className="w-32 text-right text-text-muted">{fmt.format(new Date(h.at))}</span>
            </button>
          ))}
        </div>
        <div className="flex justify-between">
          <Button variant="outline" size="sm" className="h-8 gap-1.5 text-xs" disabled={!list.length || clear.isPending} onClick={() => { if (confirm(t('api.history.clearConfirm'))) clear.mutate() }}>
            <Trash2 className="h-3.5 w-3.5" />{t('api.history.clear')}
          </Button>
          <Button variant="ghost" size="sm" className="h-8" onClick={closeApiDialog}>{t('common.close')}</Button>
        </div>
      </DialogContent>
    </Dialog>
  )
}
