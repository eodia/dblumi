import { useEffect, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Copy, Loader2, Pencil, Plus, Table2, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import { createDataset, datasetQuery, datasetsQuery, deleteDataset, updateDataset } from '@/api/api-client'
import { datasetLimitError, normalizeRows, type DatasetTable } from '@/lib/api-client/datasets'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Tip } from '@/components/ui/tooltip'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { useCollection } from './api.store'
import { errorMessage } from './common'
import { DatasetGrid } from './DatasetGrid'
import { ChoiceDialog, DatasetHelp, type Choice } from './datasets-ui'

type Ask = { title: string; message: string; choices: Choice[] }

/** The datasets ("jeux de données") of a collection: list on the left, editable grid on the right. */
export function DatasetsDialog({ collectionId, initialId = null, onClose }: { collectionId: string; initialId?: string | null; onClose: () => void }) {
  const { t } = useI18n()
  const qc = useQueryClient()
  const { data: detail } = useCollection(collectionId)
  const canWrite = detail?.access === 'write'
  const list = useQuery(datasetsQuery(collectionId))
  const datasets = list.data ?? []
  const [selId, setSelId] = useState<string | null>(initialId)
  const full = useQuery({ ...datasetQuery(collectionId, selId ?? ''), enabled: !!selId })
  const [draft, setDraft] = useState<DatasetTable | null>(null)
  const [dirty, setDirty] = useState(false)
  const [renaming, setRenaming] = useState<string | null>(null)
  const [newName, setNewName] = useState('')
  const [ask, setAsk] = useState<Ask | null>(null)
  const [error, setError] = useState('')

  useEffect(() => {
    if (!selId && datasets[0] && !initialId) setSelId(datasets[0].id)
  }, [datasets, selId, initialId])

  useEffect(() => {
    if (full.data && full.data.id === selId && !dirty) setDraft({ columns: full.data.columns, rows: normalizeRows(full.data.columns.length, full.data.rows) })
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [full.data, selId])

  const invalidateList = () => qc.invalidateQueries({ queryKey: ['api-datasets', collectionId] })
  const current = datasets.find((d) => d.id === selId)

  /** Runs `action` at once, or after confirming that the unsaved changes can be dropped. */
  const guard = (action: () => void) => {
    if (!dirty) return action()
    setAsk({
      title: t('api.ds.discardTitle'),
      message: t('api.ds.discardMessage', { name: current?.name ?? '' }),
      choices: [{ label: t('api.ds.discard'), variant: 'destructive', onSelect: () => { setDirty(false); action() } }],
    })
  }

  const open = (id: string | null) => {
    setSelId(id)
    setDraft(null)
    setDirty(false)
    setError('')
  }

  const save = useMutation({
    mutationFn: () => updateDataset(collectionId, selId!, draft!),
    onSuccess: async (ds) => {
      setDirty(false)
      if (ds && typeof ds === 'object' && 'columns' in ds) qc.setQueryData(['api-dataset', collectionId, ds.id], ds)
      await invalidateList()
      toast.success(t('api.ds.saved'))
    },
    onError: (e) => setError(errorMessage(e)),
  })

  const create = useMutation({
    mutationFn: (input: { name: string; columns: string[]; rows: string[][] }) => createDataset(collectionId, input),
    onSuccess: async (ds) => { await invalidateList(); open(ds.id) },
    onError: (e) => setError(errorMessage(e)),
  })

  const rename = useMutation({
    mutationFn: ({ id, name }: { id: string; name: string }) => updateDataset(collectionId, id, { name }),
    onSuccess: async () => { setRenaming(null); await invalidateList() },
    onError: (e) => setError(errorMessage(e)),
  })

  const remove = useMutation({
    mutationFn: (id: string) => deleteDataset(collectionId, id),
    onSuccess: async (_, id) => {
      qc.removeQueries({ queryKey: ['api-dataset', collectionId, id] })
      if (id === selId) open(null)
      await invalidateList()
    },
    onError: (e) => setError(errorMessage(e)),
  })

  const duplicate = async (id: string, name: string) => {
    try {
      const ds = await qc.fetchQuery(datasetQuery(collectionId, id))
      create.mutate({ name: t('api.copyName', { name }), columns: ds.columns, rows: ds.rows })
    } catch (e) {
      setError(errorMessage(e))
    }
  }

  const canSave = canWrite && dirty && !!draft && !!selId && !datasetLimitError(draft) && !save.isPending
  const close = () => guard(onClose)
  const item = (active: boolean) => cn('group flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-xs', active ? 'bg-primary/10 text-foreground' : 'text-text-muted hover:bg-surface-raised hover:text-foreground')

  return (
    <Dialog open onOpenChange={(o) => { if (!o) close() }}>
      <DialogContent
        className="sm:max-w-[1100px] h-[80vh] flex flex-col gap-3"
        onEscapeKeyDown={(e) => {
          const target = e.target instanceof HTMLElement ? e.target : null
          if (target?.closest('[data-grid-editing]')) e.preventDefault()
        }}
        onKeyDown={(e) => {
          if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
            e.preventDefault()
            if (canSave) save.mutate()
          }
        }}
      >
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2 text-base">
            <Table2 className="h-4 w-4" />{t('api.ds.title', { name: detail?.collection.name ?? '' })}
            <DatasetHelp />
          </DialogTitle>
        </DialogHeader>
        <div className="flex min-h-0 flex-1 gap-3">
          <div className="flex w-56 shrink-0 flex-col gap-1 border-r border-border pr-3">
            <div className="flex items-center justify-between px-2 text-[10px] uppercase tracking-wide text-text-muted">
              {t('api.ds.list')}
              {canWrite && (
                <Tip label={t('api.ds.new')}>
                  <button aria-label={t('api.ds.new')} className="rounded p-0.5 hover:text-foreground" onClick={() => guard(() => create.mutate({ name: t('api.ds.defaultName', { n: datasets.length + 1 }), columns: [], rows: [] }))}>
                    <Plus className="h-3.5 w-3.5" />
                  </button>
                </Tip>
              )}
            </div>
            <div className="flex min-h-0 flex-1 flex-col gap-0.5 overflow-y-auto">
              {list.isLoading && <Loader2 className="m-2 h-4 w-4 animate-spin" />}
              {!list.isLoading && datasets.length === 0 && <p className="px-2 text-[11px] text-text-muted">{t('api.ds.empty')}</p>}
              {datasets.map((d) => (
                renaming === d.id ? (
                  <form key={d.id} onSubmit={(ev) => { ev.preventDefault(); if (newName.trim()) rename.mutate({ id: d.id, name: newName.trim() }) }}>
                    <Input autoFocus className="h-7 text-xs" value={newName} onChange={(ev) => setNewName(ev.target.value)} onBlur={() => setRenaming(null)} onFocus={(ev) => ev.currentTarget.select()} />
                  </form>
                ) : (
                  <div key={d.id} className={item(d.id === selId)} role="button" onClick={() => { if (d.id !== selId) guard(() => open(d.id)) }}>
                    <span className="flex-1 truncate">{d.name}</span>
                    <span className="text-[10px] group-hover:hidden">{d.rowCount}</span>
                    {canWrite && (
                      <span className="hidden items-center gap-0.5 group-hover:flex">
                        <Tip label={t('api.rename')}><button aria-label={t('api.rename')} onClick={(ev) => { ev.stopPropagation(); setRenaming(d.id); setNewName(d.name) }}><Pencil className="h-3 w-3" /></button></Tip>
                        <Tip label={t('api.duplicate')}><button aria-label={t('api.duplicate')} onClick={(ev) => { ev.stopPropagation(); void duplicate(d.id, d.name) }}><Copy className="h-3 w-3" /></button></Tip>
                        <Tip label={t('common.delete')}>
                          <button
                            aria-label={t('common.delete')}
                            className="hover:text-destructive"
                            onClick={(ev) => {
                              ev.stopPropagation()
                              setAsk({ title: t('api.ds.deleteTitle'), message: t('api.ds.deleteConfirm', { name: d.name }), choices: [{ label: t('common.delete'), variant: 'destructive', onSelect: () => remove.mutate(d.id) }] })
                            }}
                          >
                            <Trash2 className="h-3 w-3" />
                          </button>
                        </Tip>
                      </span>
                    )}
                  </div>
                )
              ))}
            </div>
          </div>
          <div className="flex min-w-0 flex-1 flex-col gap-2">
            {!selId ? (
              <p className="m-auto text-xs text-text-muted">{datasets.length ? t('api.ds.pick') : t('api.ds.emptyHint')}</p>
            ) : !draft ? (
              full.isError ? <p className="text-xs text-destructive">{errorMessage(full.error)}</p> : <Loader2 className="m-auto h-5 w-5 animate-spin" />
            ) : (
              <DatasetGrid
                table={draft}
                name={current?.name ?? 'dataset'}
                readOnly={!canWrite}
                onChange={(next) => { setDraft(next); setDirty(true); setError('') }}
              />
            )}
            {error && <p className="text-xs text-destructive">{error}</p>}
            {canWrite && selId && draft && (
              <div className="flex items-center justify-end gap-2">
                {dirty && <span className="mr-auto text-xs text-amber-600">{t('api.ds.unsaved')}</span>}
                <Button variant="ghost" size="sm" className="h-8" disabled={!dirty} onClick={() => { setDirty(false); if (full.data) setDraft({ columns: full.data.columns, rows: normalizeRows(full.data.columns.length, full.data.rows) }) }}>
                  {t('common.cancel')}
                </Button>
                <Tip label="Ctrl+S">
                  <Button size="sm" className="h-8 gap-1.5" disabled={!canSave} onClick={() => save.mutate()}>
                    {save.isPending && <Loader2 className="h-3.5 w-3.5 animate-spin" />}{t('api.save')}
                  </Button>
                </Tip>
              </div>
            )}
          </div>
        </div>
        {ask && <ChoiceDialog title={ask.title} message={ask.message} choices={ask.choices} onClose={() => setAsk(null)} />}
      </DialogContent>
    </Dialog>
  )
}
