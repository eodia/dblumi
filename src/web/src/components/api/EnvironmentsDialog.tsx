import { useEffect, useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { Copy, Loader2, Pencil, Plus, Trash2, Layers, Zap, Globe } from 'lucide-react'
import { createEnvironment, deleteEnvironment, putCollectionSpec, updateEnvironment } from '@/api/api-client'
import type { ApiVar, CollectionDetail } from '@/lib/api-client/types'
import { selectRuntimeVars, useApiRuntimeStore } from '@/lib/api-client/runtime.store'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { closeApiDialog, unwrap, useCollection } from './api.store'
import { errorMessage } from './common'
import { VarsTable, varsForSave } from './VarsTable'
import { Tip } from '@/components/ui/tooltip'

type Sel = { kind: 'collection' } | { kind: 'runtime' } | { kind: 'env'; id: string }

export function EnvironmentsDialog({ collectionId }: { collectionId: string }) {
  const { t } = useI18n()
  const qc = useQueryClient()
  const { data: detail, isLoading } = useCollection(collectionId)
  const canWrite = detail?.access === 'write'
  const [sel, setSel] = useState<Sel>({ kind: 'collection' })
  const [draft, setDraft] = useState<ApiVar[]>([])
  const [dirty, setDirty] = useState(false)
  const [renaming, setRenaming] = useState<string | null>(null)
  const [newName, setNewName] = useState('')
  const [error, setError] = useState('')
  const runtime = useApiRuntimeStore(selectRuntimeVars(collectionId))
  const clearRuntime = useApiRuntimeStore((s) => s.clear)

  const invalidate = () => qc.invalidateQueries({ queryKey: ['api-collection', collectionId] })

  const source = (d: CollectionDetail | undefined, s: Sel): ApiVar[] => {
    if (!d) return []
    if (s.kind === 'collection') return d.collection.spec.vars
    if (s.kind === 'env') return d.environments.find((e) => e.id === s.id)?.variables ?? []
    return []
  }

  useEffect(() => {
    if (!dirty) setDraft(source(detail, sel))
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [detail, sel])

  const select = (s: Sel) => {
    setSel(s)
    setDirty(false)
    setDraft(source(detail, s))
    setError('')
  }

  const save = useMutation({
    mutationFn: async () => {
      if (!detail) return
      if (sel.kind === 'collection') await putCollectionSpec(collectionId, { ...detail.collection.spec, vars: varsForSave(draft) })
      else if (sel.kind === 'env') await updateEnvironment(collectionId, sel.id, { variables: varsForSave(draft) })
    },
    onSuccess: async () => { setDirty(false); await invalidate() },
    onError: (e) => setError(errorMessage(e)),
  })

  const create = useMutation({
    mutationFn: (input: { name: string; variables?: ApiVar[] }) => createEnvironment(collectionId, input),
    onSuccess: async (res) => { const env = unwrap<{ id: string }>(res, 'environment'); await invalidate(); setDirty(false); setSel({ kind: 'env', id: env.id }) },
    onError: (e) => setError(errorMessage(e)),
  })

  const rename = useMutation({
    mutationFn: ({ id, name }: { id: string; name: string }) => updateEnvironment(collectionId, id, { name }),
    onSuccess: async () => { setRenaming(null); await invalidate() },
    onError: (e) => setError(errorMessage(e)),
  })

  const remove = useMutation({
    mutationFn: (id: string) => deleteEnvironment(collectionId, id),
    onSuccess: async () => { select({ kind: 'collection' }); await invalidate() },
    onError: (e) => setError(errorMessage(e)),
  })

  const envs = detail?.environments ?? []
  const item = (active: boolean) => cn('group flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-xs', active ? 'bg-primary/10 text-foreground' : 'text-text-muted hover:bg-surface-raised hover:text-foreground')

  return (
    <Dialog open onOpenChange={(o) => { if (!o) closeApiDialog() }}>
      <DialogContent className="sm:max-w-[900px] h-[75vh] flex flex-col gap-3">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2 text-base">
            <Layers className="h-4 w-4" />{t('api.env.title', { name: detail?.collection.name ?? '' })}
          </DialogTitle>
        </DialogHeader>
        {isLoading && <Loader2 className="h-4 w-4 animate-spin" />}
        <div className="flex min-h-0 flex-1 gap-3">
          <div className="flex w-56 shrink-0 flex-col gap-1 border-r border-border pr-3">
            <button className={item(sel.kind === 'collection')} onClick={() => select({ kind: 'collection' })}>
              <Globe className="h-3.5 w-3.5" />{t('api.env.collectionVars')}
            </button>
            <button className={item(sel.kind === 'runtime')} onClick={() => select({ kind: 'runtime' })}>
              <Zap className="h-3.5 w-3.5" />{t('api.env.runtimeVars')}
              <span className="ml-auto text-[10px]">{Object.keys(runtime).length || ''}</span>
            </button>
            <div className="mt-2 flex items-center justify-between px-2 text-[10px] uppercase tracking-wide text-text-muted">
              {t('api.environments')}
              {canWrite && (
                <Tip label={t('api.env.new')}><button aria-label={t('api.env.new')} className="rounded p-0.5 hover:text-foreground" onClick={() => create.mutate({ name: t('api.env.defaultName', { n: envs.length + 1 }) })}>
                  <Plus className="h-3.5 w-3.5" />
                </button></Tip>
              )}
            </div>
            <div className="flex min-h-0 flex-1 flex-col gap-0.5 overflow-y-auto">
              {envs.length === 0 && <p className="px-2 text-[11px] text-text-muted">{t('api.env.empty')}</p>}
              {envs.map((e) => (
                renaming === e.id ? (
                  <form key={e.id} onSubmit={(ev) => { ev.preventDefault(); if (newName.trim()) rename.mutate({ id: e.id, name: newName.trim() }) }}>
                    <Input autoFocus className="h-7 text-xs" value={newName} onChange={(ev) => setNewName(ev.target.value)} onBlur={() => setRenaming(null)} />
                  </form>
                ) : (
                  <div key={e.id} className={item(sel.kind === 'env' && sel.id === e.id)} role="button" onClick={() => select({ kind: 'env', id: e.id })}>
                    <span className="flex-1 truncate">{e.name}</span>
                    {canWrite && (
                      <span className="hidden items-center gap-0.5 group-hover:flex">
                        <Tip label={t('api.rename')}><button aria-label={t('api.rename')} onClick={(ev) => { ev.stopPropagation(); setRenaming(e.id); setNewName(e.name) }}><Pencil className="h-3 w-3" /></button></Tip>
                        <Tip label={t('api.duplicate')}><button aria-label={t('api.duplicate')} onClick={(ev) => { ev.stopPropagation(); create.mutate({ name: t('api.copyName', { name: e.name }), variables: varsForSave(e.variables.map((v) => (v.secret ? { ...v, value: '', hasValue: false } : v))) }) }}><Copy className="h-3 w-3" /></button></Tip>
                        <Tip label={t('common.delete')}><button aria-label={t('common.delete')} className="hover:text-destructive" onClick={(ev) => { ev.stopPropagation(); if (confirm(t('api.env.deleteConfirm', { name: e.name }))) remove.mutate(e.id) }}><Trash2 className="h-3 w-3" /></button></Tip>
                      </span>
                    )}
                  </div>
                )
              ))}
            </div>
          </div>
          <div className="flex min-w-0 flex-1 flex-col gap-2">
            {sel.kind === 'runtime' ? (
              <>
                <p className="text-xs text-text-muted">{t('api.env.runtimeHint')}</p>
                <div className="min-h-0 flex-1 overflow-y-auto rounded-md border border-border">
                  {Object.entries(runtime).length === 0 && <p className="p-3 text-xs text-text-muted">{t('api.env.runtimeEmpty')}</p>}
                  {Object.entries(runtime).map(([k, v]) => (
                    <div key={k} className="flex border-b border-border text-xs last:border-b-0">
                      <span className="w-1/3 truncate px-2 py-1 font-mono">{k}</span>
                      <Tip label={v}><span className="flex-1 truncate border-l border-border px-2 py-1 font-mono text-text-muted">{v}</span></Tip>
                    </div>
                  ))}
                </div>
                <div className="flex justify-end">
                  <Button variant="outline" size="sm" className="h-8 text-xs" disabled={!Object.keys(runtime).length} onClick={() => clearRuntime(collectionId)}>{t('api.env.runtimeClear')}</Button>
                </div>
              </>
            ) : (
              <>
                <p className="text-xs text-text-muted">{sel.kind === 'collection' ? t('api.env.collectionHint') : t('api.env.envHint')}</p>
                <div className="min-h-0 flex-1 overflow-y-auto">
                  <VarsTable vars={draft} readOnly={!canWrite} allowSecret personal={{ collectionId, environmentId: sel.kind === 'env' ? sel.id : null }} onChange={(v) => { setDraft(v); setDirty(true) }} />
                </div>
                {error && <p className="text-xs text-destructive">{error}</p>}
                {canWrite && (
                  <div className="flex justify-end gap-2">
                    <Button variant="ghost" size="sm" className="h-8" disabled={!dirty} onClick={() => { setDirty(false); setDraft(source(detail, sel)) }}>{t('common.cancel')}</Button>
                    <Button size="sm" className="h-8 gap-1.5" disabled={!dirty || save.isPending} onClick={() => save.mutate()}>
                      {save.isPending && <Loader2 className="h-3.5 w-3.5 animate-spin" />}{t('api.save')}
                    </Button>
                  </div>
                )}
              </>
            )}
          </div>
        </div>
      </DialogContent>
    </Dialog>
  )
}
