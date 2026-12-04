import { useEffect, useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { Folder, Globe, Loader2, Pencil } from 'lucide-react'
import { putCollectionSpec, updateFolder } from '@/api/api-client'
import type { ApiScopeSpec } from '@/lib/api-client/types'
import type { Connection } from '@/api/connections'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { useI18n, type TranslationKey } from '@/i18n'
import { cn } from '@/lib/utils'
import { closeApiDialog, openApiDialog, useCollection } from './api.store'
import { errorMessage, KvTable } from './common'
import { AuthEditor, DocsEditor, ScriptEditors, TestsEditor } from './ApiRequestPanels'
import { VarsTable, varsForSave } from './VarsTable'
import { knownVariables } from './run'
import { CredentialHint } from './CredentialHint'
import { replaceWithVariable, uniqueVarName, type CredentialCandidate } from '@/lib/api-client/secrets'
import { toast } from 'sonner'

type ScopeTab = 'headers' | 'auth' | 'vars' | 'script' | 'tests' | 'docs'
const TABS: ScopeTab[] = ['headers', 'auth', 'vars', 'script', 'tests', 'docs']

export function ScopeSettingsDialog({ collectionId, folderId }: { collectionId: string; folderId: string | null }) {
  const { t } = useI18n()
  const qc = useQueryClient()
  const { data: detail } = useCollection(collectionId)
  const canWrite = detail?.access === 'write'
  const folder = folderId ? detail?.folders.find((f) => f.id === folderId) : undefined
  const original = folderId ? folder?.spec : detail?.collection.spec
  const [spec, setSpec] = useState<ApiScopeSpec | null>(null)
  const [tab, setTab] = useState<ScopeTab>('headers')
  const [error, setError] = useState('')

  useEffect(() => {
    if (original && !spec) setSpec(original)
  }, [original, spec])

  const save = useMutation({
    mutationFn: async () => {
      if (!spec) return
      const next = { ...spec, vars: varsForSave(spec.vars) }
      if (folderId) await updateFolder(collectionId, folderId, { spec: next })
      else await putCollectionSpec(collectionId, next)
    },
    onSuccess: async () => {
      await qc.invalidateQueries({ queryKey: ['api-collection', collectionId] })
      closeApiDialog()
    },
    onError: (e) => setError(errorMessage(e)),
  })

  const vars = knownVariables(detail, folder?.parentId ?? null, null, {})
  const editConnection = () => {
    const conn = qc.getQueryData<Connection[]>(['api-collections'])?.find((c) => c.id === collectionId)
    if (conn) openApiDialog({ kind: 'collection', editing: conn })
  }
  const set = (p: Partial<ApiScopeSpec>) => spec && setSpec({ ...spec, ...p })
  // The collection's own credential becomes a secret variable of the collection, saved with the rest.
  const convert = (c: CredentialCandidate) => {
    if (!spec) return
    const name = uniqueVarName(c.suggested, spec.vars.map((v) => v.name.trim()))
    setSpec({ ...replaceWithVariable(spec, c.target, name), vars: [...spec.vars, { name, value: c.value, secret: true, enabled: true }] })
    toast.success(t('api.secret.convertedDraft', { name }))
  }

  return (
    <Dialog open onOpenChange={(o) => { if (!o) closeApiDialog() }}>
      <DialogContent className="sm:max-w-[860px] h-[75vh] flex flex-col gap-3">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2 text-base">
            {folderId ? <Folder className="h-4 w-4" /> : <Globe className="h-4 w-4" />}
            {folderId ? t('api.scope.folderTitle', { name: folder?.name ?? '' }) : t('api.scope.collectionTitle', { name: detail?.collection.name ?? '' })}
          </DialogTitle>
        </DialogHeader>
        {!folderId && detail && (
          <div className="flex items-center gap-2 rounded-md border border-border px-3 py-2 text-xs">
            <span className="text-text-muted">{t('api.scope.baseUrl')}</span>
            <code className="flex-1 truncate font-mono">{detail.collection.baseUrl || '—'}</code>
            <span className="text-[11px] text-text-muted">{'{{baseUrl}}'}</span>
            <Button variant="ghost" size="sm" className="h-6 gap-1 px-2 text-[11px]" onClick={editConnection}><Pencil className="h-3 w-3" />{t('api.scope.editConnection')}</Button>
          </div>
        )}
        <div className="flex items-center gap-0.5 border-b border-border">
          {TABS.map((x) => (
            <button key={x} onClick={() => setTab(x)} className={cn('border-b-2 px-2 py-1.5 text-[11px]', tab === x ? 'border-primary text-foreground' : 'border-transparent text-text-muted hover:text-foreground')}>
              {t(`api.tab.${x}` as TranslationKey)}
            </button>
          ))}
        </div>
        <div className="min-h-0 flex-1 overflow-auto">
          {!spec && <Loader2 className="h-4 w-4 animate-spin" />}
          {spec && tab === 'headers' && (
            <>
              {!folderId && canWrite && <CredentialHint spec={spec} onConvert={convert} />}
              <KvTable rows={spec.headers} headers readOnly={!canWrite} onChange={(headers) => set({ headers })} />
            </>
          )}
          {spec && tab === 'auth' && (
            <>
              {!folderId && canWrite && <CredentialHint spec={spec} onConvert={convert} />}
              <AuthEditor auth={spec.auth} readOnly={!canWrite} allowInherit={!!folderId} vars={vars} onChange={(auth) => set({ auth })} />
            </>
          )}
          {spec && tab === 'vars' && (
            <div className="flex flex-col gap-1">
              <p className="text-[11px] text-text-muted">{folderId ? t('api.scope.folderVarsHint') : t('api.env.collectionHint')}</p>
              <VarsTable vars={spec.vars} readOnly={!canWrite} allowSecret={!folderId} personal={folderId ? undefined : { collectionId, environmentId: null }} onChange={(v) => set({ vars: v })} />
            </div>
          )}
          {spec && tab === 'script' && <ScriptEditors script={spec.script} readOnly={!canWrite} onChange={(script) => set({ script })} />}
          {spec && tab === 'tests' && <TestsEditor value={spec.tests} readOnly={!canWrite} onChange={(tests) => set({ tests })} />}
          {spec && tab === 'docs' && <DocsEditor value={spec.docs} readOnly={!canWrite} onChange={(docs) => set({ docs })} />}
        </div>
        {error && <p className="text-xs text-destructive">{error}</p>}
        <div className="flex justify-end gap-2">
          <Button variant="ghost" size="sm" className="h-8" onClick={closeApiDialog}>{canWrite ? t('common.cancel') : t('common.close')}</Button>
          {canWrite && (
            <Button size="sm" className="h-8 gap-1.5" disabled={!spec || save.isPending} onClick={() => save.mutate()}>
              {save.isPending && <Loader2 className="h-3.5 w-3.5 animate-spin" />}{t('api.save')}
            </Button>
          )}
        </div>
      </DialogContent>
    </Dialog>
  )
}
