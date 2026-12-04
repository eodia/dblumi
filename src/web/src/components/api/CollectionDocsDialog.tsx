import { useMemo } from 'react'
import { BookOpen, Download, Loader2 } from 'lucide-react'
import { DEFAULT_DOC_LABELS, toHtml, toMarkdown, type DocLabels } from '@/lib/api-client/docgen'
import { toOpenApi, toOpenApiYaml } from '@/lib/api-client/to-openapi'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { useI18n, type TranslationKey } from '@/i18n'
import { useThemeStore } from '@/stores/theme.store'
import { closeApiDialog, useCollection } from './api.store'
import { downloadText, safeFileName } from './actions'

/** Readable documentation of a collection, previewed in a sandboxed iframe, with Markdown / HTML / OpenAPI downloads. */
export function CollectionDocsDialog({ collectionId }: { collectionId: string }) {
  const { t, locale } = useI18n()
  const { data: detail } = useCollection(collectionId)
  const dark = useThemeStore((s) => s.theme === 'dark')

  const labels = useMemo<DocLabels>(() => {
    const out = { ...DEFAULT_DOC_LABELS }
    for (const k of Object.keys(out) as (keyof DocLabels)[]) out[k] = t(`api.collDocs.label.${k}` as TranslationKey)
    return out
  }, [t])

  const preview = useMemo(() => (detail ? toHtml(detail, { labels, theme: dark ? 'dark' : 'light', lang: locale }) : ''), [detail, labels, dark, locale])
  const safe = safeFileName(detail?.collection.name ?? '')

  const exports: { label: string; run: () => void }[] = detail
    ? [
        { label: 'Markdown', run: () => downloadText(`${safe}.md`, toMarkdown(detail, labels), 'text/markdown') },
        { label: 'HTML', run: () => downloadText(`${safe}.html`, toHtml(detail, { labels, theme: 'auto', lang: locale }), 'text/html') },
        { label: 'OpenAPI (JSON)', run: () => downloadText(`${safe}.openapi.json`, JSON.stringify(toOpenApi(detail), null, 2), 'application/json') },
        { label: 'OpenAPI (YAML)', run: () => downloadText(`${safe}.openapi.yaml`, toOpenApiYaml(detail), 'application/yaml') },
      ]
    : []

  return (
    <Dialog open onOpenChange={(o) => { if (!o) closeApiDialog() }}>
      <DialogContent className="flex h-[85vh] flex-col gap-3 sm:max-w-[1100px]">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2 text-base"><BookOpen className="h-4 w-4" />{t('api.collDocs.title', { name: detail?.collection.name ?? '' })}</DialogTitle>
        </DialogHeader>
        <div className="min-h-0 flex-1 overflow-hidden rounded-md border border-border">
          {detail
            ? <iframe aria-label={t('api.collDocs.preview')} className="h-full w-full border-0" sandbox="allow-same-origin allow-popups allow-popups-to-escape-sandbox" srcDoc={preview} />
            : <Loader2 className="m-3 h-4 w-4 animate-spin" />}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-xs text-text-muted">{t('api.collDocs.download')}</span>
          {exports.map((e) => (
            <Button key={e.label} variant="outline" size="sm" className="h-8 gap-1.5 text-xs" onClick={e.run}>
              <Download className="h-3.5 w-3.5" />{e.label}
            </Button>
          ))}
          <Button variant="ghost" size="sm" className="ml-auto h-8" onClick={closeApiDialog}>{t('common.close')}</Button>
        </div>
      </DialogContent>
    </Dialog>
  )
}
