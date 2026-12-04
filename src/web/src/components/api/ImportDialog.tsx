import { useRef, useState, type ReactNode } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { FileUp, FolderOpen, Link2, Loader2, Terminal, Upload } from 'lucide-react'
import { toast } from 'sonner'
import { fetchOpenApiSpec, importCollection } from '@/api/api-client'
import { connectionsApi } from '@/api/connections'
import { detectAndParse, type ImportBundle, type ImportFile } from '@/lib/api-client/import'
import { withOpenApiSource } from '@/lib/api-client/openapi-sync'
import { parseCurl } from '@/lib/api-client/curl'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { closeApiDialog, useApiCollections } from './api.store'
import { errorMessage, selectClass } from './common'
import { Select } from '@/components/ui/select'

type Source = 'files' | 'url' | 'curl'

async function readFiles(list: FileList | null): Promise<ImportFile[]> {
  if (!list) return []
  const files = Array.from(list).filter((f) => !/(^|\/)(node_modules|\.git)\//.test(f.webkitRelativePath || f.name))
  return Promise.all(files.map(async (f) => ({ path: f.webkitRelativePath || f.name, content: await f.text() })))
}

export function ImportDialog({ collectionId }: { collectionId: string | null }) {
  const { t } = useI18n()
  return (
    <Dialog open onOpenChange={(o) => { if (!o) closeApiDialog() }}>
      <DialogContent className="flex max-h-[85vh] flex-col gap-0 p-0 sm:max-w-[640px]">
        <DialogHeader className="px-5 pb-1 pt-5">
          <DialogTitle className="flex items-center gap-2 text-base"><Upload className="h-4 w-4" />{t('api.import.title')}</DialogTitle>
        </DialogHeader>
        <ImportPanel collectionId={collectionId} onDone={closeApiDialog} />
      </DialogContent>
    </Dialog>
  )
}

/** The import form: files or cURL, into an existing collection or a new one. */
export function ImportPanel({ collectionId, onDone }: { collectionId: string | null; onDone: () => void }) {
  const { t } = useI18n()
  const qc = useQueryClient()
  const { data } = useApiCollections()
  const writable = (data ?? []).filter((c) => !c.readOnly)
  const [source, setSource] = useState<Source>('files')
  const [files, setFiles] = useState<ImportFile[]>([])
  const [curl, setCurl] = useState('')
  const [url, setUrl] = useState('')
  const [urlDoc, setUrlDoc] = useState<ImportFile | null>(null)
  const [fetching, setFetching] = useState(false)
  const [fetchError, setFetchError] = useState('')
  const [target, setTarget] = useState<string>(collectionId ?? '__new')
  const [name, setName] = useState('')
  const [busy, setBusy] = useState(false)
  const fileRef = useRef<HTMLInputElement>(null)
  const dirRef = useRef<HTMLInputElement>(null)

  let bundle: ImportBundle | null = null
  let parseError = ''
  try {
    if (source === 'files' && files.length) bundle = detectAndParse({ files })
    if (source === 'url' && urlDoc) bundle = detectAndParse({ files: [urlDoc] })
    if (source === 'curl' && curl.trim()) {
      const r = parseCurl(curl)
      bundle = { folders: [], requests: [{ name: r.name, folderRef: null, spec: r.spec }], environments: [] }
    }
  } catch (e) {
    parseError = errorMessage(e)
  }

  const pick = async (list: FileList | null) => {
    setFiles(await readFiles(list))
    if (fileRef.current) fileRef.current.value = ''
    if (dirRef.current) dirRef.current.value = ''
  }

  const fetchUrl = async () => {
    const target = url.trim()
    if (!target) return
    setFetching(true)
    setFetchError('')
    setUrlDoc(null)
    try {
      const res = await fetchOpenApiSpec(target)
      setUrlDoc({ path: target, content: res.text })
    } catch (e) {
      setFetchError(errorMessage(e))
    } finally {
      setFetching(false)
    }
  }

  const run = async () => {
    if (!bundle) return
    const b = source === 'url' ? withOpenApiSource(bundle, { url: url.trim() })
      : source === 'files' && files.length === 1 ? withOpenApiSource(bundle, { fileName: files[0]?.path.split(/[\\/]/).pop() ?? '' })
      : bundle
    setBusy(true)
    try {
      let id = target
      if (target === '__new') {
        const finalName = (name.trim() || b.name || t('api.import.defaultName')).slice(0, 200)
        const res = await connectionsApi.create({
          name: finalName,
          driver: 'http',
          ssl: false,
          ...(b.baseUrl ? { host: b.baseUrl } : {}),
          options: { tlsVerify: 'true', timeoutMs: '30000', followRedirects: 'true' },
        })
        id = res.connection.id
      }
      const counts = await importCollection(id, {
        ...(b.spec ? { spec: b.spec } : {}),
        folders: b.folders,
        requests: b.requests,
        environments: b.environments,
      })
      const c = counts as { folders?: number; requests?: number; environments?: number }
      toast.success(t('api.import.done', { requests: c.requests ?? b.requests.length, folders: c.folders ?? b.folders.length, environments: c.environments ?? b.environments.length }))
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['api-collections'] }),
        qc.invalidateQueries({ queryKey: ['api-collection', id] }),
      ])
      onDone()
    } catch (e) {
      toast.error(errorMessage(e))
    } finally {
      setBusy(false)
    }
  }

  const tabBtn = (s: Source, icon: ReactNode, label: string) => (
    <button onClick={() => setSource(s)} className={cn('flex items-center gap-1.5 border-b-2 px-3 py-1.5 text-xs', source === s ? 'border-primary text-foreground' : 'border-transparent text-text-muted hover:text-foreground')}>
      {icon}{label}
    </button>
  )

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex flex-1 flex-col gap-3 overflow-y-auto p-5">
        <div className="flex border-b border-border">
          {tabBtn('files', <FileUp className="h-3.5 w-3.5" />, t('api.import.files'))}
          {tabBtn('url', <Link2 className="h-3.5 w-3.5" />, t('api.import.url'))}
          {tabBtn('curl', <Terminal className="h-3.5 w-3.5" />, t('api.import.curl'))}
        </div>
        {source === 'url' && (
          <div className="flex flex-col gap-2">
            <p className="text-xs text-text-muted">{t('api.import.urlHint')}</p>
            <form className="flex gap-2" onSubmit={(e) => { e.preventDefault(); void fetchUrl() }}>
              <Input className="h-8 flex-1 font-mono text-xs" placeholder="https://petstore3.swagger.io/api/v3/openapi.json" value={url} onChange={(e) => { setUrl(e.target.value); setUrlDoc(null) }} autoFocus />
              <Button type="submit" variant="outline" size="sm" className="h-8 gap-1.5 text-xs" disabled={!url.trim() || fetching}>
                {fetching && <Loader2 className="h-3.5 w-3.5 animate-spin" />}{t('api.import.fetch')}
              </Button>
            </form>
            {fetchError && <p className="text-xs text-destructive">{fetchError}</p>}
          </div>
        )}
        {source === 'files' ? (
          <div className="flex flex-col gap-2">
            <p className="text-xs text-text-muted">{t('api.import.filesHint')}</p>
            <div className="flex gap-2">
              <Button variant="outline" size="sm" className="h-8 gap-1.5 text-xs" onClick={() => fileRef.current?.click()}><FileUp className="h-3.5 w-3.5" />{t('api.import.pickFiles')}</Button>
              <Button variant="outline" size="sm" className="h-8 gap-1.5 text-xs" onClick={() => dirRef.current?.click()}><FolderOpen className="h-3.5 w-3.5" />{t('api.import.pickFolder')}</Button>
              <input ref={fileRef} type="file" className="hidden" multiple accept=".json,.yaml,.yml,.bru" onChange={(e) => void pick(e.target.files)} />
              <input ref={dirRef} type="file" className="hidden" {...({ webkitdirectory: '', directory: '' } as Record<string, string>)} onChange={(e) => void pick(e.target.files)} />
            </div>
            {files.length > 0 && <p className="truncate text-[11px] text-text-muted">{t('api.import.filesCount', { count: files.length })} — {files.slice(0, 3).map((f) => f.path).join(', ')}{files.length > 3 ? '…' : ''}</p>}
          </div>
        ) : source === 'curl' ? (
          <textarea className="h-40 w-full resize-none rounded-md border border-border bg-transparent p-2 font-mono text-xs outline-none focus:border-primary" spellCheck={false} placeholder="curl https://api.example.com/users -H 'Accept: application/json'" value={curl} onChange={(e) => setCurl(e.target.value)} />
        ) : null}
        {parseError && <p className="text-xs text-destructive">{parseError}</p>}
        {bundle && (
          <div className="rounded-md border border-border px-3 py-2 text-xs">
            <p className="font-medium">{bundle.name || t('api.import.preview')}</p>
            <p className="text-text-muted">{t('api.import.counts', { requests: bundle.requests.length, folders: bundle.folders.length, environments: bundle.environments.length })}</p>
            {bundle.baseUrl && <p className="truncate font-mono text-text-muted">{bundle.baseUrl}</p>}
          </div>
        )}
        <div className="flex flex-col gap-1.5">
          <label className="text-xs text-text-muted">{t('api.import.target')}</label>
          <Select className={selectClass} value={target} onValueChange={(v) => setTarget(v)}>
            <option value="__new">{t('api.import.newCollection')}</option>
            {writable.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
          </Select>
          {target === '__new' && <Input className="h-8 text-xs" placeholder={bundle?.name || t('api.import.defaultName')} value={name} onChange={(e) => setName(e.target.value)} />}
        </div>
      </div>
      <div className="flex justify-end gap-2 border-t border-border-subtle px-5 py-3">
          <Button variant="ghost" size="sm" className="h-8" onClick={onDone}>{t('common.cancel')}</Button>
          <Button size="sm" className="h-8 gap-1.5" disabled={!bundle || busy} onClick={() => void run()}>
            {busy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}{t('api.import.run')}
          </Button>
      </div>
    </div>
  )
}
