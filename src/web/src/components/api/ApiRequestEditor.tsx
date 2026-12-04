import { useCallback, useEffect, useMemo, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Check, ChevronDown, Copy, Layers, Loader2, MoreHorizontal, Save, Send, Settings2, Sparkles, Square, Lock } from 'lucide-react'
import { toast } from 'sonner'
import { HTTP_METHODS, type ApiRequestSpec, type CollectionDetail } from '@/lib/api-client/types'
import { toCurl } from '@/lib/api-client/curl'
import { selectEnvironment, selectRuntimeVars, useApiRuntimeStore } from '@/lib/api-client/runtime.store'
import { useEditorStore, type QueryTab } from '@/stores/editor.store'
import { useCopilotInfo } from '@/api/settings'
import { Button } from '@/components/ui/button'
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from '@/components/ui/resizable'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { useI18n, type TranslationKey } from '@/i18n'
import { cn, copyText } from '@/lib/utils'
import { methodClass, selectClass, errorMessage } from './common'
import { personalVarsQuery, putCollectionSpec } from '@/api/api-client'
import {
  hasPersonalValue, missingSecretValues, replaceWithVariable, uniqueVarName, usedVariables, type CredentialCandidate,
} from '@/lib/api-client/secrets'
import { CredentialHint } from './CredentialHint'
import { varsForSave } from './VarsTable'
import { displayUrl, splitUrl, VarInput } from './VarInput'
import {
  AssertPanel, AuthEditor, BodyPanel, DocsEditor, HeadersPanel, ScriptEditors, SettingsPanel, TestsEditor, VarsPanel,
} from './ApiRequestPanels'
import { KvTable } from './common'
import { ApiResponsePanel } from './ApiResponsePanel'
import { executeRequest, folderChain, isAborted, knownVariables } from './run'
import { openApiDialog, saveApiTab, setTabResponse, useApiResponseStore, useCollection } from './api.store'
import { Select } from '@/components/ui/select'
import { Tip } from '@/components/ui/tooltip'
import { Segmented } from '@/components/ui/segmented'

type ReqTab = 'params' | 'body' | 'headers' | 'auth' | 'vars' | 'script' | 'assert' | 'tests' | 'docs' | 'settings'
const REQ_TABS: ReqTab[] = ['params', 'body', 'headers', 'auth', 'vars', 'script', 'assert', 'tests', 'docs', 'settings']

/** The environment picker of a collection (the choice is remembered per collection). */
export function EnvironmentSelect({ collectionId, detail, className }: { collectionId: string; detail: CollectionDetail | undefined; className?: string | undefined }) {
  const { t } = useI18n()
  const envId = useApiRuntimeStore(selectEnvironment(collectionId))
  const setEnvironment = useApiRuntimeStore((s) => s.setEnvironment)
  const envs = detail?.environments ?? []
  const current = envs.find((e) => e.id === envId)
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Tip label={t('api.env.select')}><Button
          variant="outline"
          size="sm"
          className={cn('h-8 max-w-[180px] gap-1.5 px-2.5 text-xs font-normal', !current && 'text-muted-foreground', className)}
        >
          <Layers className={cn('h-3.5 w-3.5 shrink-0', current && 'text-primary')} />
          <span className="truncate">{current?.name ?? t('api.env.none')}</span>
          <ChevronDown className="h-3.5 w-3.5 shrink-0 opacity-60" />
        </Button></Tip>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-56">
        <DropdownMenuItem className="gap-2 text-xs" onClick={() => setEnvironment(collectionId, null)}>
          <Check className={cn('h-3.5 w-3.5', current && 'invisible')} />
          <span className="text-muted-foreground">{t('api.env.none')}</span>
        </DropdownMenuItem>
        {envs.map((e) => (
          <DropdownMenuItem key={e.id} className="gap-2 text-xs" onClick={() => setEnvironment(collectionId, e.id)}>
            <Check className={cn('h-3.5 w-3.5', current?.id !== e.id && 'invisible')} />
            <span className="truncate">{e.name}</span>
          </DropdownMenuItem>
        ))}
        <DropdownMenuSeparator />
        <DropdownMenuItem className="gap-2 text-xs" onClick={() => openApiDialog({ kind: 'environments', collectionId })}>
          <Settings2 className="h-3.5 w-3.5" />{t('api.env.manage')}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

/** The id of the selected environment, when it still exists. */
export function useSelectedEnvironment(collectionId: string, detail: CollectionDetail | undefined): string | null {
  const envId = useApiRuntimeStore(selectEnvironment(collectionId))
  return detail?.environments.some((e) => e.id === envId) ? envId : null
}

function count(spec: ApiRequestSpec, tab: ReqTab): number {
  switch (tab) {
    case 'params': return spec.params.filter((p) => p.enabled).length
    case 'headers': return spec.headers.filter((p) => p.enabled).length
    case 'vars': return spec.vars.pre.length + spec.vars.post.length
    case 'assert': return spec.asserts.filter((a) => a.enabled).length
    default: return 0
  }
}

function hasContent(spec: ApiRequestSpec, tab: ReqTab): boolean {
  switch (tab) {
    case 'body': return spec.body.mode !== 'none'
    case 'auth': return spec.auth.type !== 'inherit'
    case 'script': return !!(spec.script.pre.trim() || spec.script.post.trim())
    case 'tests': return !!spec.tests.trim()
    case 'docs': return !!spec.docs.trim()
    case 'settings': return spec.settings.timeoutMs !== undefined || spec.settings.followRedirects !== undefined
    default: return false
  }
}

export function ApiRequestEditor({ tab }: { tab: QueryTab }) {
  const { t } = useI18n()
  const qc = useQueryClient()
  const a = tab.api!
  const { data: detail } = useCollection(a.collectionId)
  const canWrite = detail?.access === 'write'
  const envId = useSelectedEnvironment(a.collectionId, detail)
  const runtime = useApiRuntimeStore(selectRuntimeVars(a.collectionId))
  const vars = useMemo(() => knownVariables(detail, a.folderId, envId, runtime), [detail, a.folderId, envId, runtime])
  const { data: personal } = useQuery(personalVarsQuery(a.collectionId))
  // Shown only: the secrets having a value (shared or personal) are known, never displayed.
  const displayVars = useMemo(() => {
    const marks: Record<string, string> = {}
    const env = detail?.environments.find((e) => e.id === envId)
    const layers = [{ vars: detail?.collection.spec.vars ?? [], environmentId: null }, ...(env ? [{ vars: env.variables, environmentId: env.id }] : [])]
    for (const l of layers) {
      for (const v of l.vars) {
        if (v.enabled && v.secret && v.name.trim() && (v.hasValue || hasPersonalValue(personal, l.environmentId, v.name))) marks[v.name.trim()] = '••••••'
      }
    }
    return { ...marks, ...vars }
  }, [detail, envId, personal, vars])
  const response = useApiResponseStore((s) => s.byTab[tab.id])
  const { data: copilot } = useCopilotInfo()
  const [reqTab, setReqTab] = useState<ReqTab>('params')
  const spec = a.spec

  const patch = useCallback((p: Partial<ApiRequestSpec>) => {
    const cur = useEditorStore.getState().tabs.find((x) => x.id === tab.id)?.api
    if (!cur) return
    useEditorStore.getState().updateApiTab(tab.id, { spec: { ...cur.spec, ...p }, dirty: true })
  }, [tab.id])

  const send = useCallback(async () => {
    const cur = useEditorStore.getState().tabs.find((x) => x.id === tab.id)
    if (!cur?.api || useApiResponseStore.getState().byTab[tab.id]?.loading) return
    // A secret nobody gave a value would be sent empty: say which, and where to set it.
    const env = detail?.environments.find((e) => e.id === envId)
    const overridden = [
      ...(detail ? folderChain(detail.folders, cur.api.folderId) : []).flatMap((f) => f.spec.vars.filter((v) => v.enabled).map((v) => v.name.trim())),
      ...cur.api.spec.vars.pre.filter((r) => r.enabled).map((r) => r.name.trim()),
      ...Object.keys(useApiRuntimeStore.getState().vars[cur.api.collectionId] ?? {}),
    ]
    const missing = missingSecretValues(
      usedVariables(cur.api.spec),
      [...(env ? [{ vars: env.variables, environmentId: env.id }] : []), { vars: detail?.collection.spec.vars ?? [], environmentId: null }],
      personal,
      overridden,
    )
    if (missing.length) {
      setTabResponse(tab.id, { loading: false, abort: null, outcome: { result: null, tests: [], logs: [], errors: [t('api.personal.missingSend', { names: missing.map((n) => `{{${n}}}`).join(', ') })], sent: cur.api.spec } })
      return
    }
    const controller = new AbortController()
    setTabResponse(tab.id, { loading: true, abort: controller })
    try {
      const outcome = await executeRequest({
        collectionId: cur.api.collectionId,
        detail,
        spec: cur.api.spec,
        requestId: cur.api.requestId,
        folderId: cur.api.folderId,
        name: cur.name,
        environmentId: envId,
        signal: controller.signal,
      })
      setTabResponse(tab.id, { loading: false, outcome, abort: null })
      void qc.invalidateQueries({ queryKey: ['api-history', cur.api.collectionId] })
    } catch (e) {
      if (isAborted(e)) setTabResponse(tab.id, { loading: false, abort: null })
      else setTabResponse(tab.id, { loading: false, abort: null, outcome: { result: null, tests: [], logs: [], errors: [e instanceof Error ? e.message : String(e)], sent: cur.api.spec } })
    }
  }, [tab.id, detail, envId, qc, personal, t])

  // A literal credential of the request moves into a new secret variable of the collection.
  const convertCredential = useCallback(async (c: CredentialCandidate) => {
    if (!detail) return
    const cur = useEditorStore.getState().tabs.find((x) => x.id === tab.id)?.api
    if (!cur) return
    const taken = [...detail.collection.spec.vars, ...detail.environments.flatMap((e) => e.variables)].map((v) => v.name.trim())
    const name = uniqueVarName(c.suggested, taken)
    try {
      await putCollectionSpec(cur.collectionId, {
        ...detail.collection.spec,
        vars: [...varsForSave(detail.collection.spec.vars), { name, value: c.value, secret: true, enabled: true }],
      })
      const next = replaceWithVariable({ auth: cur.spec.auth, headers: cur.spec.headers }, c.target, name)
      patch({ auth: next.auth, headers: next.headers })
      await qc.invalidateQueries({ queryKey: ['api-collection', cur.collectionId] })
      toast.success(t('api.secret.converted', { name }))
    } catch (e) {
      toast.error(errorMessage(e))
    }
  }, [detail, tab.id, patch, qc, t])

  const cancel = useCallback(() => {
    useApiResponseStore.getState().byTab[tab.id]?.abort?.abort()
  }, [tab.id])

  const save = useCallback(() => {
    if (!canWrite) {
      toast.error(t('api.readOnlySave'))
      return
    }
    void saveApiTab(tab.id, qc, { saved: t('api.saved') })
  }, [canWrite, tab.id, qc, t])

  // Ctrl+Enter sends (captured before CodeMirror inserts a line).
  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
        e.preventDefault()
        e.stopPropagation()
        void send()
      } else if ((e.ctrlKey || e.metaKey) && !e.shiftKey && (e.key === 's' || e.key === 'S')) {
        e.preventDefault()
        e.stopPropagation()
        save()
      }
    }
    window.addEventListener('keydown', handler, true)
    return () => window.removeEventListener('keydown', handler, true)
  }, [send, save])

  const folderPath = detail ? folderChain(detail.folders, a.folderId).map((f) => f.name) : []
  const url = displayUrl(spec.url, spec.params)
  const loading = !!response?.loading

  return (
    <div className="flex h-full min-h-0 flex-col">
      {/* Name and location */}
      <div className="flex items-center gap-1.5 border-b border-border px-3 py-1 text-xs text-text-muted">
        <span className="truncate">{detail?.collection.name ?? '…'}</span>
        {folderPath.map((n, i) => <span key={i} className="truncate">/ {n}</span>)}
        <span>/</span>
        <input
          className="min-w-[120px] flex-1 bg-transparent font-medium text-foreground outline-none"
          value={tab.name}
          onChange={(e) => useEditorStore.getState().updateApiTab(tab.id, { name: e.target.value, dirty: true })}
        />
        {!a.requestId && <span className="rounded bg-surface-raised px-1.5 text-[10px]">{t('api.draft')}</span>}
        {detail && !canWrite && <Tip label={t('api.readOnlyHint')}><span className="flex items-center gap-1 text-[10px]"><Lock className="h-3 w-3" />{t('api.readOnly')}</span></Tip>}
      </div>

      {/* Method, URL, environment, send */}
      <div className="flex items-center gap-2 border-b border-border px-3 py-2">
        <Select
          className={cn(selectClass, 'h-8 w-[92px] font-mono font-bold', methodClass(spec.method))}
          value={spec.method}
          onValueChange={(v) => patch({ method: v })}
        >
          {HTTP_METHODS.map((m) => <option key={m} value={m} className={methodClass(m)}>{m}</option>)}
          {!HTTP_METHODS.includes(spec.method as (typeof HTTP_METHODS)[number]) && <option value={spec.method}>{spec.method}</option>}
        </Select>
        <VarInput
          className="h-8"
          value={url}
          vars={displayVars}
          placeholder="{{baseUrl}}/users"
          onChange={(text) => patch(splitUrl(text, spec.params))}
          onEnter={() => void send()}
        />
        <EnvironmentSelect collectionId={a.collectionId} detail={detail} className="h-8" />
        {loading ? (
          <Button size="sm" variant="outline" className="h-8 gap-1.5" onClick={cancel}>
            <Square className="h-3 w-3 fill-current" />{t('api.cancel')}
          </Button>
        ) : (
          <Tip label="Ctrl+Entrée"><Button size="sm" className="h-8 gap-1.5" onClick={() => void send()}>
            <Send className="h-3.5 w-3.5" />{t('api.send')}
          </Button></Tip>
        )}
        <Tip label={`${t('api.save')} (Ctrl+S)`}><Button aria-label={`${t('api.save')} (Ctrl+S)`} size="sm" variant="ghost" className="h-8 w-8 p-0" disabled={!canWrite} onClick={save}>
          {a.dirty ? <Save className="h-4 w-4 text-primary" /> : <Save className="h-4 w-4" />}
        </Button></Tip>
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button size="sm" variant="ghost" className="h-8 w-8 p-0"><MoreHorizontal className="h-4 w-4" /></Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="w-56">
            <DropdownMenuItem className="gap-2 text-xs" onClick={async () => { await copyText(toCurl(spec, vars)); toast.success(t('api.curlCopied')) }}>
              <Copy className="h-3.5 w-3.5" />{t('api.copyCurl')}
            </DropdownMenuItem>
            {copilot?.enabled && (
              <DropdownMenuItem className="gap-2 text-xs" onClick={() => openApiDialog({ kind: 'generate', collectionId: a.collectionId, tabId: tab.id })}>
                <Sparkles className="h-3.5 w-3.5" />{t('api.generate')}
              </DropdownMenuItem>
            )}
            <DropdownMenuSeparator />
            <DropdownMenuItem className="gap-2 text-xs" onClick={() => openApiDialog({ kind: 'environments', collectionId: a.collectionId })}>
              <Settings2 className="h-3.5 w-3.5" />{t('api.environments')}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
        {loading && <Loader2 className="h-4 w-4 animate-spin text-primary" />}
      </div>

      <ResizablePanelGroup direction="horizontal" autoSaveId="dblumi-api-h" className="min-h-0 flex-1">
        <ResizablePanel defaultSize={50} minSize={25} id="api-request">
          <div className="flex h-full min-h-0 flex-col">
            <div
              className="flex items-center overflow-x-auto border-b border-border px-2 py-1.5 [scrollbar-width:none]"
              onWheel={(e) => { if (e.deltaY !== 0) e.currentTarget.scrollLeft += e.deltaY }}
            >
              <Segmented
                value={reqTab}
                onChange={setReqTab}
                items={REQ_TABS.map((x) => {
                  const n = count(spec, x)
                  return {
                    value: x,
                    label: (
                      <>
                        {t(`api.tab.${x}` as TranslationKey)}
                        {n > 0 && <span className="text-[10px] text-primary">{n}</span>}
                        {hasContent(spec, x) && <span className="h-1 w-1 rounded-full bg-primary" />}
                      </>
                    ),
                  }
                })}
              />
            </div>
            <div className="min-h-0 flex-1 overflow-auto p-3">
              {reqTab === 'params' && <KvTable rows={spec.params} onChange={(params) => patch({ params })} />}
              {reqTab === 'body' && <BodyPanel spec={spec} patch={patch} readOnly={false} />}
              {reqTab === 'headers' && (
                <>
                  {canWrite && <CredentialHint spec={spec} onConvert={convertCredential} />}
                  <HeadersPanel rows={spec.headers} onChange={(headers) => patch({ headers })} readOnly={false} />
                </>
              )}
              {reqTab === 'auth' && (
                <>
                  {canWrite && <CredentialHint spec={spec} onConvert={convertCredential} />}
                  <AuthEditor auth={spec.auth} onChange={(auth) => patch({ auth })} readOnly={false} allowInherit vars={displayVars} />
                </>
              )}
              {reqTab === 'vars' && <VarsPanel spec={spec} patch={patch} readOnly={false} />}
              {reqTab === 'script' && <ScriptEditors script={spec.script} onChange={(script) => patch({ script })} readOnly={false} />}
              {reqTab === 'assert' && <AssertPanel asserts={spec.asserts} onChange={(asserts) => patch({ asserts })} readOnly={false} />}
              {reqTab === 'tests' && <TestsEditor value={spec.tests} onChange={(tests) => patch({ tests })} readOnly={false} />}
              {reqTab === 'docs' && <DocsEditor value={spec.docs} onChange={(docs) => patch({ docs })} readOnly={false} />}
              {reqTab === 'settings' && <SettingsPanel spec={spec} patch={patch} readOnly={false} />}
            </div>
          </div>
        </ResizablePanel>
        <ResizableHandle withHandle />
        <ResizablePanel defaultSize={50} minSize={20} id="api-response">
          <ApiResponsePanel outcome={response?.outcome ?? null} loading={loading} onCancel={cancel} />
        </ResizablePanel>
      </ResizablePanelGroup>
    </div>
  )
}
