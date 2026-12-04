import { useEffect, useRef, useState, type ReactNode } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { FileUp, Loader2, RefreshCcw } from 'lucide-react'
import { toast } from 'sonner'
import { createFolder, createRequest, deleteRequest, fetchOpenApiSpec, putCollectionSpec, updateRequest } from '@/api/api-client'
import { parseOpenApi } from '@/lib/api-client/import'
import { diffOpenApi, type SyncField, type SyncPlan } from '@/lib/api-client/openapi-sync'
import type { ApiCollectionOpenApi } from '@/lib/api-client/types'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { useI18n, type TranslationKey } from '@/i18n'
import { closeApiDialog, useCollection } from './api.store'
import { errorMessage, MethodBadge } from './common'
import { varsForSave } from './VarsTable'

const FIELD_KEYS: Record<SyncField, TranslationKey> = {
  method: 'api.sync.field.method',
  url: 'api.sync.field.url',
  params: 'api.sync.field.params',
  headers: 'api.sync.field.headers',
  body: 'api.sync.field.body',
  docs: 'api.sync.field.docs',
  vars: 'api.sync.field.vars',
}

/** Resync of a collection with its OpenAPI document: fetch (URL) or file, diff preview, then apply the checked changes. */
export function OpenApiSyncDialog({ collectionId }: { collectionId: string }) {
  const { t } = useI18n()
  const qc = useQueryClient()
  const { data: detail } = useCollection(collectionId)
  const origin = detail?.collection.spec.openapi
  const [url, setUrl] = useState('')
  const [source, setSource] = useState<{ url?: string; fileName?: string } | null>(null)
  const [plan, setPlan] = useState<SyncPlan | null>(null)
  const [added, setAdded] = useState<Set<string>>(new Set())
  const [changed, setChanged] = useState<Set<string>>(new Set())
  const [removed, setRemoved] = useState<Set<string>>(new Set())
  const [loading, setLoading] = useState(false)
  const [applying, setApplying] = useState(false)
  const [error, setError] = useState('')
  const fileRef = useRef<HTMLInputElement>(null)
  const started = useRef(false)

  const load = (text: string, src: { url?: string; fileName?: string }) => {
    if (!detail) return
    const p = diffOpenApi(detail, parseOpenApi(text))
    setPlan(p)
    setSource(src)
    setAdded(new Set(p.added.map((a) => a.key)))
    setChanged(new Set(p.changed.map((c) => c.requestId)))
    setRemoved(new Set())
  }

  const fetchUrl = async (target: string) => {
    if (!target.trim()) return
    setLoading(true)
    setError('')
    setPlan(null)
    try {
      const res = await fetchOpenApiSpec(target.trim())
      load(res.text, { url: target.trim() })
    } catch (e) {
      setError(errorMessage(e))
    } finally {
      setLoading(false)
    }
  }

  const pickFile = async (list: FileList | null) => {
    const f = list?.[0]
    if (fileRef.current) fileRef.current.value = ''
    if (!f) return
    setError('')
    setPlan(null)
    try {
      load(await f.text(), { fileName: f.name })
    } catch (e) {
      setError(errorMessage(e))
    }
  }

  useEffect(() => {
    if (!detail || started.current) return
    started.current = true
    if (origin?.url) {
      setUrl(origin.url)
      void fetchUrl(origin.url)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [detail])

  const toggle = (set: Set<string>, update: (s: Set<string>) => void, id: string) => {
    const next = new Set(set)
    if (next.has(id)) next.delete(id)
    else next.add(id)
    update(next)
  }

  const apply = async () => {
    if (!detail || !plan || !source) return
    setApplying(true)
    try {
      const folderIds = new Map<string, string>()
      for (const f of detail.folders) if (f.parentId === null && !folderIds.has(f.name)) folderIds.set(f.name, f.id)
      const folderFor = async (name: string | null): Promise<string | null> => {
        if (!name) return null
        const known = folderIds.get(name)
        if (known) return known
        const created = await createFolder(collectionId, { name, parentId: null })
        folderIds.set(name, created.id)
        return created.id
      }
      let counts = { added: 0, changed: 0, removed: 0 }
      for (const a of plan.added.filter((a) => added.has(a.key))) {
        await createRequest(collectionId, { name: a.name, folderId: await folderFor(a.folderName), spec: a.spec })
        counts.added++
      }
      for (const c of plan.changed.filter((c) => changed.has(c.requestId))) {
        await updateRequest(collectionId, c.requestId, { spec: c.spec })
        counts.changed++
      }
      for (const a of plan.adopted) await updateRequest(collectionId, a.requestId, { spec: a.spec })
      for (const r of plan.removed.filter((r) => removed.has(r.requestId))) {
        await deleteRequest(collectionId, r.requestId)
        counts.removed++
      }
      const openapi: ApiCollectionOpenApi = { ...source, importedAt: new Date().toISOString() }
      const spec = detail.collection.spec
      await putCollectionSpec(collectionId, { ...spec, vars: varsForSave(spec.vars), openapi })
      toast.success(t('api.sync.done', counts))
      await qc.invalidateQueries({ queryKey: ['api-collection', collectionId] })
      closeApiDialog()
    } catch (e) {
      toast.error(errorMessage(e))
      await qc.invalidateQueries({ queryKey: ['api-collection', collectionId] })
    } finally {
      setApplying(false)
    }
  }

  const total = plan ? added.size + changed.size + removed.size : 0
  const nothing = plan && plan.added.length + plan.changed.length + plan.removed.length === 0

  return (
    <Dialog open onOpenChange={(o) => { if (!o) closeApiDialog() }}>
      <DialogContent className="flex max-h-[85vh] flex-col gap-0 p-0 sm:max-w-[760px]">
        <DialogHeader className="px-5 pb-1 pt-5">
          <DialogTitle className="flex items-center gap-2 text-base"><RefreshCcw className="h-4 w-4" />{t('api.sync.title', { name: detail?.collection.name ?? '' })}</DialogTitle>
        </DialogHeader>
        <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-5">
          <p className="text-xs text-text-muted">
            {origin?.url ? t('api.sync.fromUrl') : origin?.fileName ? t('api.sync.fromFile', { name: origin.fileName }) : t('api.sync.noOrigin')}
          </p>
          <form className="flex gap-2" onSubmit={(e) => { e.preventDefault(); void fetchUrl(url) }}>
            <Input className="h-8 flex-1 font-mono text-xs" placeholder="https://petstore3.swagger.io/api/v3/openapi.json" value={url} onChange={(e) => setUrl(e.target.value)} />
            <Button type="submit" variant="outline" size="sm" className="h-8 gap-1.5 text-xs" disabled={!url.trim() || loading}>
              {loading && <Loader2 className="h-3.5 w-3.5 animate-spin" />}{t('api.import.fetch')}
            </Button>
            <Button type="button" variant="outline" size="sm" className="h-8 gap-1.5 text-xs" onClick={() => fileRef.current?.click()}>
              <FileUp className="h-3.5 w-3.5" />{t('api.sync.pickFile')}
            </Button>
            <input ref={fileRef} type="file" className="hidden" accept=".json,.yaml,.yml" onChange={(e) => void pickFile(e.target.files)} />
          </form>
          {error && <p className="text-xs text-destructive">{error}</p>}
          {plan && (
            <>
              <p className="text-xs text-text-muted">
                {t('api.sync.summary', { added: plan.added.length, changed: plan.changed.length, removed: plan.removed.length, unchanged: plan.unchanged })}
              </p>
              {nothing && <p className="rounded-md border border-border px-3 py-2 text-xs">{t('api.sync.upToDate')}</p>}
              {plan.added.length > 0 && (
                <Group title={t('api.sync.added')} tone="text-emerald-600 dark:text-emerald-400" all={added.size === plan.added.length} onAll={(on) => setAdded(new Set(on ? plan.added.map((a) => a.key) : []))}>
                  {plan.added.map((a) => (
                    <Row key={a.key} checked={added.has(a.key)} onToggle={() => toggle(added, setAdded, a.key)} method={a.spec.method} name={a.name} detail={a.key.slice(a.key.indexOf(' ') + 1)} extra={a.folderName ? <span className="text-text-muted">{a.folderName}</span> : null} />
                  ))}
                </Group>
              )}
              {plan.changed.length > 0 && (
                <Group title={t('api.sync.changed')} tone="text-amber-600 dark:text-amber-400" all={changed.size === plan.changed.length} onAll={(on) => setChanged(new Set(on ? plan.changed.map((c) => c.requestId) : []))}>
                  {plan.changed.map((c) => (
                    <Row
                      key={c.requestId}
                      checked={changed.has(c.requestId)}
                      onToggle={() => toggle(changed, setChanged, c.requestId)}
                      method={c.spec.method}
                      name={c.name}
                      detail={c.key.slice(c.key.indexOf(' ') + 1)}
                      extra={
                        <span className="flex flex-wrap gap-1">
                          {c.fields.map((f) => <span key={f} className="rounded bg-surface-raised px-1.5 py-0.5 text-[10px]">{t(FIELD_KEYS[f])}</span>)}
                          {c.kept.map((k) => <span key={k} className="rounded border border-border px-1.5 py-0.5 text-[10px] text-text-muted">{t('api.sync.kept', { field: t(FIELD_KEYS[k]) })}</span>)}
                        </span>
                      }
                    />
                  ))}
                </Group>
              )}
              {plan.removed.length > 0 && (
                <Group title={t('api.sync.removed')} tone="text-destructive" hint={t('api.sync.removedHint')} all={removed.size === plan.removed.length} onAll={(on) => setRemoved(new Set(on ? plan.removed.map((r) => r.requestId) : []))}>
                  {plan.removed.map((r) => (
                    <Row key={r.requestId} checked={removed.has(r.requestId)} onToggle={() => toggle(removed, setRemoved, r.requestId)} method={r.method} name={r.name} detail={r.key.slice(r.key.indexOf(' ') + 1)} extra={<span className="text-text-muted">{removed.has(r.requestId) ? t('api.sync.willDelete') : t('api.sync.willKeep')}</span>} />
                  ))}
                </Group>
              )}
            </>
          )}
        </div>
        <div className="flex justify-end gap-2 border-t border-border-subtle px-5 py-3">
          <Button variant="ghost" size="sm" className="h-8" onClick={closeApiDialog}>{t('common.cancel')}</Button>
          <Button size="sm" className="h-8 gap-1.5" disabled={!plan || applying || (total === 0 && plan.adopted.length === 0 && !!nothing && source?.url === origin?.url && source?.fileName === origin?.fileName)} onClick={() => void apply()}>
            {applying && <Loader2 className="h-3.5 w-3.5 animate-spin" />}{t('api.sync.apply')}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  )
}

function Group({ title, tone, hint, all, onAll, children }: { title: string; tone: string; hint?: string; all: boolean; onAll: (on: boolean) => void; children: ReactNode }) {
  return (
    <div className="rounded-md border border-border">
      <label className="flex items-center gap-2 border-b border-border bg-surface-raised/50 px-3 py-1.5 text-xs font-medium">
        <Checkbox checked={all} onCheckedChange={(v) => onAll(v === true)} />
        <span className={tone}>{title}</span>
        {hint && <span className="font-normal text-text-muted">— {hint}</span>}
      </label>
      <div className="max-h-56 overflow-y-auto">{children}</div>
    </div>
  )
}

function Row({ checked, onToggle, method, name, detail, extra }: { checked: boolean; onToggle: () => void; method: string; name: string; detail: string; extra: ReactNode }) {
  return (
    <label className="flex cursor-pointer items-center gap-2 border-b border-border px-3 py-1.5 text-xs last:border-b-0 hover:bg-surface-raised">
      <Checkbox checked={checked} onCheckedChange={onToggle} />
      <MethodBadge method={method} />
      <span className="min-w-0 flex-1">
        <span className="block truncate">{name}</span>
        <span className="block truncate font-mono text-[10px] text-text-muted">{detail}</span>
      </span>
      <span className="shrink-0 text-[11px]">{extra}</span>
    </label>
  )
}
