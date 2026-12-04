import { useEffect, useMemo, useRef, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { AlertCircle, ArrowLeftRight, ArrowRight, GitCompareArrows, Loader2 } from 'lucide-react'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { connectionsApi } from '@/api/connections'
import { canCompare, compareApi, type CompareSide, type CompareStatement, type DataCompareResult, type SchemaCompareResult } from '@/api/compare'
import { closeCompare, useCompareStore, type CompareMode } from '@/stores/compare.store'
import { useEditorStore } from '@/stores/editor.store'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { SidePicker, emptySide, type SideState } from './SidePicker'
import { SchemaResults } from './SchemaResults'
import { DataResults } from './DataResults'
import { ScriptPanel } from './ScriptPanel'
import { MigrationDialog } from './MigrationDialog'
import { statementsOf, toSqlScript } from './migration'
import { statementsForObjects } from './risk'
import { Tip } from '@/components/ui/tooltip'

const toApi = (s: SideState): CompareSide => ({
  connectionId: s.connectionId,
  database: s.database || undefined,
  schema: s.schema || undefined,
})

const errorMessage = (e: unknown) => (e instanceof Error ? e.message : String(e))

/** Schema and data comparison of two connections (structure / data synchronization scripts). */
export function CompareDialog() {
  const { t } = useI18n()
  const { open, preset } = useCompareStore()
  const [mode, setMode] = useState<CompareMode>('schema')
  const [source, setSource] = useState<SideState>(emptySide)
  const [target, setTarget] = useState<SideState>(emptySide)
  const [includeDrops, setIncludeDrops] = useState(false)
  const [includeViews, setIncludeViews] = useState(true)
  const [maxRows, setMaxRows] = useState('100000')
  const [schemaResult, setSchemaResult] = useState<SchemaCompareResult | null>(null)
  const [dataResult, setDataResult] = useState<DataCompareResult | null>(null)
  const [view, setView] = useState<'diff' | 'script'>('diff')
  const [running, setRunning] = useState(false)
  const [error, setError] = useState('')
  const [selectedTables, setSelectedTables] = useState<Set<string> | null>(null)
  const [migration, setMigration] = useState<CompareStatement[] | null>(null)
  // Objects kept in the script (bare names), `null`: all of them.
  const [objects, setObjects] = useState<string[] | null>(null)
  const schemaRequest = useRef(0)
  const wasOpen = useRef(false)
  useEffect(() => {
    if (open && !wasOpen.current) {
      setMode(preset?.mode ?? 'schema')
      setSource({ ...emptySide, connectionId: preset?.source?.connectionId ?? '', database: preset?.source?.database ?? '' })
      setTarget({ ...emptySide, connectionId: preset?.target?.connectionId ?? '', database: preset?.target?.database ?? '' })
      setSchemaResult(null)
      setDataResult(null)
      setSelectedTables(null)
      setObjects(null)
      setError('')
      setView('diff')
    }
    wasOpen.current = open
  }, [open, preset])

  const { data: connData } = useQuery({ queryKey: ['connections'], queryFn: connectionsApi.list, staleTime: 5 * 60_000 })
  const connections = useMemo(() => (connData?.connections ?? []).filter((c) => canCompare(c.driver)), [connData])
  const sourceConn = connections.find((c) => c.id === source.connectionId)
  const targetConn = connections.find((c) => c.id === target.connectionId)
  const targetChoices = sourceConn ? connections.filter((c) => c.driver === sourceConn.driver) : connections
  const sameDriver = !sourceConn || !targetConn || sourceConn.driver === targetConn.driver
  const ready = !!sourceConn && !!targetConn && sameDriver

  // Results are stale as soon as a side changes.
  const sidesKey = JSON.stringify([source, target])
  const lastKey = useRef(sidesKey)
  if (lastKey.current !== sidesKey) {
    lastKey.current = sidesKey
    if (schemaResult) setSchemaResult(null)
    if (dataResult) setDataResult(null)
    if (selectedTables) setSelectedTables(null)
    if (objects) setObjects(null)
    if (error) setError('')
  }

  // The tables of the data tab: the ones both sides have.
  const tablesQuery = useQuery({
    queryKey: ['compare-tables', sidesKey],
    queryFn: () => compareApi.schema(toApi(source), toApi(target), { includeViews: false }),
    enabled: open && mode === 'data' && ready,
    staleTime: 60_000,
    retry: false,
  })
  const commonTables = useMemo(
    () => (tablesQuery.data?.diff.tables ?? []).filter((x) => x.status === 'identical' || x.status === 'modified').map((x) => x.name),
    [tablesQuery.data],
  )
  const selected = selectedTables ?? new Set(commonTables)
  const toggleTable = (name: string) => {
    const next = new Set(selected)
    if (next.has(name)) next.delete(name)
    else next.add(name)
    setSelectedTables(next)
  }

  const swap = () => {
    setSource(target)
    setTarget(source)
  }

  const run = async () => {
    if (!ready) return
    setRunning(true)
    setError('')
    setObjects(null)
    try {
      if (mode === 'schema') {
        const request = ++schemaRequest.current
        const next = await compareApi.schema(toApi(source), toApi(target), { includeDrops, includeViews })
        if (request === schemaRequest.current) setSchemaResult(next)
      } else {
        const rows = Number.parseInt(maxRows, 10)
        const tables = commonTables.filter((n) => selected.has(n))
        setDataResult(await compareApi.data(toApi(source), toApi(target), tables, Number.isFinite(rows) && rows > 0 ? { maxRows: rows } : {}))
      }
      setView('diff')
    } catch (e) {
      setError(errorMessage(e))
    } finally {
      setRunning(false)
    }
  }

  // The option changes the script only: refresh it when a result is shown.
  const refreshSchema = async (drops: boolean, only: string[] | null) => {
    if (!schemaResult || !ready) return
    const request = ++schemaRequest.current
    try {
      const next = await compareApi.schema(toApi(source), toApi(target), { includeDrops: drops, includeViews, objects: only ?? undefined })
      if (request === schemaRequest.current) setSchemaResult(next)
    } catch (e) {
      setError(errorMessage(e))
    }
  }
  const toggleDrops = async (value: boolean) => {
    setIncludeDrops(value)
    await refreshSchema(value, objects)
  }
  // Schema: the server rebuilds the script for the chosen objects (dependencies included).
  const changeSchemaObjects = (next: string[] | null) => {
    setObjects(next)
    void refreshSchema(includeDrops, next)
  }

  const result = mode === 'schema' ? schemaResult : dataResult
  // Data: the statements of the chosen tables are kept client-side.
  const dataFiltered = mode === 'data' && !!dataResult && !!objects
  const statements = useMemo(() => {
    if (!result) return []
    const all = statementsOf(result)
    return dataFiltered ? statementsForObjects(all, objects, result.targetSchema) : all
  }, [result, dataFiltered, objects])
  const scriptText = result ? (dataFiltered ? toSqlScript(statements) : result.script) : ''
  const openInEditor = (sql: string) => {
    if (!result || !targetConn) return
    useEditorStore.getState().openQueryOn({ connectionId: targetConn.id, database: target.database || targetConn.database || null }, sql)
    closeCompare()
  }
  // After a migration: compare again, the target should now match.
  const recompare = () => {
    setMigration(null)
    void run()
  }

  const canRun = ready && !running && (mode === 'schema' || selected.size > 0)

  return (
    <Dialog open={open} onOpenChange={(v) => { if (!v) closeCompare() }}>
      <DialogContent className="sm:max-w-[1100px] h-[88vh] flex flex-col gap-3">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <GitCompareArrows className="h-4 w-4" />
            {t('compare.title')}
          </DialogTitle>
        </DialogHeader>

        <div className="grid grid-cols-[1fr_auto_1fr] gap-3 items-start">
          <SidePicker label={t('compare.source')} value={source} onChange={setSource} connections={connections} />
          <div className="flex flex-col items-center gap-1 pt-6">
            <ArrowRight className="h-4 w-4 text-text-muted" />
            <Tip label={t('compare.swap')}><button aria-label={t('compare.swap')} onClick={swap} className="p-1 rounded hover:bg-surface-raised text-text-muted">
              <ArrowLeftRight className="h-3.5 w-3.5" />
            </button></Tip>
          </div>
          <SidePicker label={t('compare.target')} value={target} onChange={setTarget} connections={targetChoices} />
        </div>
        {!sameDriver && (
          <p className="text-xs text-destructive flex items-center gap-1.5"><AlertCircle className="h-3.5 w-3.5" />{t('compare.sameDriver')}</p>
        )}

        <div className="flex items-center gap-3 flex-wrap">
          <Tabs value={mode} onValueChange={(v) => { setMode(v as CompareMode); setObjects(null) }}>
            <TabsList className="h-8">
              <TabsTrigger value="schema" className="text-xs px-3">{t('compare.schemaTab')}</TabsTrigger>
              <TabsTrigger value="data" className="text-xs px-3">{t('compare.dataTab')}</TabsTrigger>
            </TabsList>
          </Tabs>
          {mode === 'schema' ? (
            <>
              <Tip label={t('compare.includeDropsHint')}><label className="flex items-center gap-1.5 text-xs cursor-pointer">
                <Checkbox checked={includeDrops} onCheckedChange={(v) => void toggleDrops(v === true)} />
                {t('compare.includeDrops')}
              </label></Tip>
              <label className="flex items-center gap-1.5 text-xs cursor-pointer">
                <Checkbox checked={includeViews} onCheckedChange={(v) => setIncludeViews(v === true)} />
                {t('compare.includeViews')}
              </label>
            </>
          ) : (
            <label className="flex items-center gap-1.5 text-xs">
              {t('compare.maxRows')}
              <Input value={maxRows} onChange={(e) => setMaxRows(e.target.value.replace(/\D/g, ''))} className="h-7 w-24 text-xs" inputMode="numeric" />
            </label>
          )}
          <Button size="sm" className="ml-auto h-8 gap-1.5" disabled={!canRun} onClick={() => void run()}>
            {running ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <GitCompareArrows className="h-3.5 w-3.5" />}
            {running ? t('compare.comparing') : t('compare.compare')}
          </Button>
        </div>

        {mode === 'data' && ready && !dataResult && (
          <div className="flex flex-col gap-1.5 min-h-0 flex-1">
            {tablesQuery.isLoading && (
              <p className="text-xs text-text-muted flex items-center gap-1.5"><Loader2 className="h-3 w-3 animate-spin" />{t('compare.loadingTables')}</p>
            )}
            {tablesQuery.error && <p className="text-xs text-destructive">{errorMessage(tablesQuery.error)}</p>}
            {tablesQuery.data && commonTables.length === 0 && <p className="text-xs text-text-muted">{t('compare.noCommonTables')}</p>}
            {commonTables.length > 0 && (
              <>
                <div className="flex items-center justify-between text-xs">
                  <span className="font-medium">{t('compare.commonTables', { selected: selected.size, count: commonTables.length })}</span>
                  <span className="flex gap-2">
                    <button onClick={() => setSelectedTables(new Set(commonTables))} className="text-[11px] text-primary hover:underline">{t('compare.selectAll')}</button>
                    <button onClick={() => setSelectedTables(new Set())} className="text-[11px] text-text-muted hover:underline">{t('compare.deselectAll')}</button>
                  </span>
                </div>
                <div className="border border-border rounded-md overflow-y-auto grid grid-cols-2 md:grid-cols-3 gap-x-3 p-2 content-start flex-1 min-h-0">
                  {commonTables.map((name) => (
                    <label key={name} className="flex items-center gap-1.5 text-xs py-0.5 cursor-pointer min-w-0">
                      <Checkbox checked={selected.has(name)} onCheckedChange={() => toggleTable(name)} />
                      <span className="font-mono truncate">{name}</span>
                    </label>
                  ))}
                </div>
              </>
            )}
          </div>
        )}

        {error && <p className="text-xs text-destructive flex items-center gap-1.5"><AlertCircle className="h-3.5 w-3.5 shrink-0" />{error}</p>}

        {result && (
          <div className="flex flex-col gap-2 flex-1 min-h-0">
            <div className="flex items-center gap-2">
              <Tabs value={view} onValueChange={(v) => setView(v as 'diff' | 'script')}>
                <TabsList className="h-7">
                  <TabsTrigger value="diff" className="text-xs px-3">{t('compare.differences')}</TabsTrigger>
                  <TabsTrigger value="script" className="text-xs px-3">{t('compare.script')}</TabsTrigger>
                </TabsList>
              </Tabs>
              {mode === 'data' && (
                <button onClick={() => { setDataResult(null); setObjects(null) }} className="text-[11px] text-primary hover:underline">{t('compare.changeSelection')}</button>
              )}
            </div>
            <div className={cn('flex-1 min-h-0', view !== 'diff' && 'hidden')}>
              {mode === 'schema' && schemaResult && <SchemaResults key={schemaResult.sourceSchema + schemaResult.targetSchema}               result={schemaResult} objects={objects} onObjectsChange={changeSchemaObjects} />}
                            {mode === 'data' && dataResult && <DataResults result={dataResult} objects={objects} onObjectsChange={setObjects} />}
            </div>
            {view === 'script' && (
              <div className="flex-1 min-h-0">
                <ScriptPanel
                  key={scriptText}
                  script={scriptText}
                  statements={statements}
                  targetLabel={target.database || targetConn?.database || targetConn?.name || ''}
                  onOpen={openInEditor}
                  onExecute={targetConn && !targetConn.readOnly ? setMigration : undefined}
                />
              </div>
            )}
          </div>
        )}

        {!result && !(mode === 'data' && ready) && !error && (
          <p className="text-xs text-text-muted flex-1">{ready ? t('compare.readyHint') : t('compare.pickSides')}</p>
        )}

        {migration && targetConn && (
          <MigrationDialog
            open
            onOpenChange={(v) => { if (!v) setMigration(null) }}
            connection={targetConn}
            side={toApi(target)}
            statements={migration}
            onRecompare={recompare}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}
