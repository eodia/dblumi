import { useEffect, useMemo, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  AlertCircle, ArrowLeft, CalendarClock, CheckCircle2, DatabaseBackup, Download, FileCode2, FlaskConical, History, Loader2, Pencil, Play,
  Plus, Trash2, XCircle,
} from 'lucide-react'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { connectionsApi, schemaQuery, type Connection } from '@/api/connections'
import { downloadRun, tasksApi, type ScheduledTask, type TaskInput, type TaskKind, type TaskRun } from '@/api/tasks'
import { apiCollectionQuery, apiCollectionsQuery, datasetsQuery } from '@/api/api-client'
import type { ApiFolder } from '@/lib/api-client/types'
import { useAuthStore } from '@/stores/auth.store'
import { can } from '@/lib/permissions'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { closeTasks, useTasksStore, type TasksPreset } from './tasks.store'
import {
  browserTimeZone, defaultSchedule, describeCron, formatBytes, fromCron, toCron, weekdayName, type Schedule, type SchedulePreset,
} from './cron'
import { Select } from '@/components/ui/select'
import { Tip } from '@/components/ui/tooltip'

const selectClass =
  'h-8 rounded-md border border-input bg-background px-2 text-xs focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring'
const errorMessage = (e: unknown) => (e instanceof Error ? e.message : String(e))
// Backups go through the driver dumps; Redis has no SQL to run.
const canRunSql = (c: Connection | undefined) => !!c && c.driver !== 'mongodb' && c.driver !== 'redis'

type View = { kind: 'list' } | { kind: 'edit'; task: ScheduledTask | null } | { kind: 'runs'; task: ScheduledTask }

/** The folders of a collection in tree order, with their depth. */
function folderOptions(folders: ApiFolder[]): { folder: ApiFolder; depth: number }[] {
  const out: { folder: ApiFolder; depth: number }[] = []
  const seen = new Set<string>()
  const walk = (parentId: string | null, depth: number) => {
    folders
      .filter((f) => f.parentId === parentId && !seen.has(f.id))
      .sort((a, b) => a.sortOrder - b.sortOrder || a.name.localeCompare(b.name))
      .forEach((f) => {
        seen.add(f.id)
        out.push({ folder: f, depth })
        walk(f.id, depth + 1)
      })
  }
  walk(null, 0)
  return out
}

function KindIcon({ kind }: { kind: TaskKind }) {
  if (kind === 'backup') return <DatabaseBackup className="h-4 w-4 text-primary shrink-0" />
  if (kind === 'api_run') return <FlaskConical className="h-4 w-4 text-primary shrink-0" />
  return <FileCode2 className="h-4 w-4 text-primary shrink-0" />
}

function StatusIcon({ status }: { status: string | null | undefined }) {
  if (status === 'success') return <CheckCircle2 className="h-3.5 w-3.5 text-emerald-500" />
  if (status === 'error') return <XCircle className="h-3.5 w-3.5 text-destructive" />
  if (status === 'running') return <Loader2 className="h-3.5 w-3.5 animate-spin text-primary" />
  return null
}

/** Scheduled backups and SQL scripts: list, form, run history. */
export function ScheduledTasksDialog() {
  const { t } = useI18n()
  const { open, preset } = useTasksStore()
  const [view, setView] = useState<View>({ kind: 'list' })

  useEffect(() => {
    if (open) setView(preset ? { kind: 'edit', task: null } : { kind: 'list' })
  }, [open, preset])

  return (
    <Dialog open={open} onOpenChange={(v) => { if (!v) closeTasks() }}>
      <DialogContent className="sm:max-w-[900px] h-[82vh] flex flex-col gap-3">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            {view.kind !== 'list' && (
              <Tip label={t('tasks.back')}><button aria-label={t('tasks.back')} onClick={() => setView({ kind: 'list' })} className="p-1 -ml-1 rounded hover:bg-surface-raised text-text-muted">
                <ArrowLeft className="h-4 w-4" />
              </button></Tip>
            )}
            <CalendarClock className="h-4 w-4" />
            {view.kind === 'list' && t('tasks.title')}
            {view.kind === 'edit' && (view.task ? t('tasks.editTitle', { name: view.task.name }) : t('tasks.newTitle'))}
            {view.kind === 'runs' && t('tasks.runsTitle', { name: view.task.name })}
          </DialogTitle>
        </DialogHeader>
        {open && view.kind === 'list' && <TaskList onEdit={(task) => setView({ kind: 'edit', task })} onRuns={(task) => setView({ kind: 'runs', task })} />}
        {open && view.kind === 'edit' && (
          <TaskForm task={view.task} preset={view.task ? null : preset} onDone={() => setView({ kind: 'list' })} />
        )}
        {open && view.kind === 'runs' && <RunList task={view.task} />}
      </DialogContent>
    </Dialog>
  )
}

function useFormatDate() {
  const { locale } = useI18n()
  return (iso: string | null | undefined) => (iso ? new Date(iso).toLocaleString(locale, { dateStyle: 'short', timeStyle: 'short' }) : '—')
}

function TaskList({ onEdit, onRuns }: { onEdit: (t: ScheduledTask | null) => void; onRuns: (t: ScheduledTask) => void }) {
  const { t, locale } = useI18n()
  const qc = useQueryClient()
  const user = useAuthStore((s) => s.user)
  const canWrite = !!user?.isAdmin
  const fmt = useFormatDate()
  const [error, setError] = useState('')
  const { data, isLoading } = useQuery({
    queryKey: ['tasks'],
    queryFn: tasksApi.list,
    refetchInterval: (q) => (q.state.data?.tasks.some((x) => x.running) ? 2000 : 30_000),
  })
  const tasks = data?.tasks ?? []

  const run = useMutation({
    mutationFn: (id: string) => tasksApi.run(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: ['tasks'] }),
    onError: (e) => setError(errorMessage(e)),
  })
  const toggle = useMutation({
    mutationFn: (task: ScheduledTask) => tasksApi.update(task.id, { ...toInput(task), enabled: !task.enabled }),
    onSuccess: () => qc.invalidateQueries({ queryKey: ['tasks'] }),
    onError: (e) => setError(errorMessage(e)),
  })
  const remove = useMutation({
    mutationFn: (id: string) => tasksApi.delete(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: ['tasks'] }),
    onError: (e) => setError(errorMessage(e)),
  })

  return (
    <div className="flex flex-col gap-2 flex-1 min-h-0">
      <div className="flex items-center gap-2">
        <p className="text-xs text-text-muted flex-1">{t('tasks.intro')}</p>
        {canWrite && (
          <Button size="sm" className="h-8 gap-1.5" onClick={() => onEdit(null)}>
            <Plus className="h-3.5 w-3.5" />{t('tasks.new')}
          </Button>
        )}
      </div>
      {error && <p className="text-xs text-destructive flex items-center gap-1.5"><AlertCircle className="h-3.5 w-3.5 shrink-0" />{error}</p>}
      <div className="flex-1 min-h-0 overflow-y-auto border border-border rounded-md divide-y divide-border">
        {isLoading && <p className="p-4 text-xs text-text-muted flex items-center gap-1.5"><Loader2 className="h-3 w-3 animate-spin" />{t('common.loading')}</p>}
        {!isLoading && tasks.length === 0 && <p className="p-6 text-center text-xs text-text-muted">{t('tasks.empty')}</p>}
        {tasks.map((task) => (
          <div key={task.id} className={cn('flex items-center gap-3 px-3 py-2', !task.enabled && 'opacity-60')}>
            <KindIcon kind={task.kind} />
            <div className="min-w-0 flex-1">
              <div className="text-sm font-medium truncate">{task.name}</div>
              <div className="text-[11px] text-text-muted truncate">
                {task.connectionName ?? task.connectionId}{task.database ? ` · ${task.database}` : ''} · {describeCron(task.cron, t, locale) ?? task.cron}
                {task.timezone !== 'UTC' ? ` (${task.timezone})` : ' (UTC)'}
                {user && task.userId !== user.id && task.ownerEmail ? ` · ${task.ownerEmail}` : ''}
              </div>
            </div>
            <div className="text-[11px] text-text-muted text-right w-40 shrink-0">
              <div className="flex items-center justify-end gap-1">
                <StatusIcon status={task.running ? 'running' : task.lastStatus} />
                {t('tasks.lastRun')} {fmt(task.lastRunAt)}
              </div>
              <div>{t('tasks.nextRun')} {task.enabled ? fmt(task.nextRunAt) : t('tasks.disabled')}</div>
            </div>
            {canWrite && (
              <Tip label={t('tasks.enabled')}><Switch checked={task.enabled} onCheckedChange={() => toggle.mutate(task)} /></Tip>
            )}
            <div className="flex items-center gap-0.5">
              {canWrite && (
                <IconButton title={t('tasks.runNow')} disabled={task.running || run.isPending} onClick={() => run.mutate(task.id)}>
                  {task.running ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />}
                </IconButton>
              )}
              <IconButton title={t('tasks.history')} onClick={() => onRuns(task)}><History className="h-3.5 w-3.5" /></IconButton>
              {canWrite && <IconButton title={t('tasks.edit')} onClick={() => onEdit(task)}><Pencil className="h-3.5 w-3.5" /></IconButton>}
              {canWrite && (
                <IconButton
                  title={t('tasks.delete')}
                  onClick={() => { if (window.confirm(t('tasks.deleteConfirm', { name: task.name }))) remove.mutate(task.id) }}
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </IconButton>
              )}
            </div>
          </div>
        ))}
      </div>
    </div>
  )
}

function IconButton({ title, onClick, disabled, children }: { title: string; onClick: () => void; disabled?: boolean; children: React.ReactNode }) {
  return (
    <Tip label={title}><button aria-label={title} disabled={disabled} onClick={onClick} className="p-1.5 rounded hover:bg-surface-raised text-text-muted hover:text-foreground disabled:opacity-40">
      {children}
    </button></Tip>
  )
}

function toInput(task: ScheduledTask): TaskInput {
  return {
    name: task.name,
    kind: task.kind,
    connectionId: task.connectionId,
    database: task.database,
    options: task.options,
    cron: task.cron,
    timezone: task.timezone,
    enabled: task.enabled,
    retention: task.retention,
  }
}

function TaskForm({ task, preset, onDone }: { task: ScheduledTask | null; preset: TasksPreset | null; onDone: () => void }) {
  const { t, locale } = useI18n()
  const qc = useQueryClient()
  const { data: connData } = useQuery({ queryKey: ['connections'], queryFn: connectionsApi.list, staleTime: 5 * 60_000 })
  const connections = connData?.connections ?? []

  const [name, setName] = useState(task?.name ?? '')
  const [kind, setKind] = useState<TaskKind>(task?.kind ?? 'backup')
  const [connectionId, setConnectionId] = useState(task?.connectionId ?? preset?.connectionId ?? '')
  const [database, setDatabase] = useState(task?.database ?? preset?.database ?? '')
  const [allTables, setAllTables] = useState(!task?.options.tables?.length)
  const [tables, setTables] = useState<Set<string>>(new Set(task?.options.tables ?? []))
  const [includeData, setIncludeData] = useState(task?.options.includeData ?? true)
  const [compress, setCompress] = useState(task?.options.compress ?? false)
  const [sql, setSql] = useState(task?.options.sql ?? '')
  const [collectionId, setCollectionId] = useState(task?.kind === 'api_run' ? task.options.collectionId ?? task.connectionId : '')
  const [folderId, setFolderId] = useState(task?.options.folderId ?? '')
  const [environmentId, setEnvironmentId] = useState(task?.options.environmentId ?? '')
  const [datasetId, setDatasetId] = useState(task?.options.datasetId ?? '')
  const [stopOnFailure, setStopOnFailure] = useState(task?.options.stopOnFailure ?? false)
  const [schedule, setSchedule] = useState<Schedule>(task ? fromCron(task.cron) : defaultSchedule)
  const [timezone, setTimezone] = useState(task?.timezone ?? browserTimeZone())
  const [retention, setRetention] = useState(String(task?.retention ?? 7))
  const [enabled, setEnabled] = useState(task?.enabled ?? true)
  const [error, setError] = useState('')

  const conn = connections.find((c) => c.id === connectionId)
  useEffect(() => {
    if (!name && !task && conn) setName(t('tasks.defaultName', { name: conn.name }))
    // Only when a connection is picked first.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [conn?.id])

  const isApiRun = kind === 'api_run'
  const collectionsQ = useQuery({ ...apiCollectionsQuery, enabled: isApiRun })
  const collections = collectionsQ.data ?? []
  const detailQ = useQuery({ ...apiCollectionQuery(isApiRun ? collectionId : null) })
  const datasetsQ = useQuery({ ...datasetsQuery(collectionId), enabled: isApiRun && !!collectionId })
  const folders = useMemo(() => folderOptions(detailQ.data?.folders ?? []), [detailQ.data])
  const environments = detailQ.data?.environments ?? []
  const datasets = datasetsQ.data ?? []
  const collection = collections.find((c) => c.id === collectionId)
  useEffect(() => {
    if (!name && !task && collection) setName(t('tasks.apiDefaultName', { name: collection.name }))
    // Only when a collection is picked first.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [collection?.id])
  const pickCollection = (id: string) => {
    setCollectionId(id)
    setFolderId('')
    setEnvironmentId('')
    setDatasetId('')
  }

  const schemaQ = useQuery({ ...schemaQuery(connectionId || null, database || null), enabled: !!connectionId && kind === 'backup' && !allTables })
  const tableNames = useMemo(
    () => (schemaQ.data?.tables ?? []).filter((x) => !x.type || x.type === 'table').map((x) => x.name),
    [schemaQ.data],
  )

  const cron = toCron(schedule)
  const description = describeCron(cron, t, locale)
  const previewQ = useQuery({
    queryKey: ['tasks-preview', cron, timezone],
    queryFn: () => tasksApi.preview(cron, timezone),
    enabled: cron.split(/\s+/).length >= 1 && !!timezone,
    retry: false,
    staleTime: 60_000,
  })
  const timeZones = useMemo(() => {
    const intl = Intl as unknown as { supportedValuesOf?: (k: string) => string[] }
    return ['UTC', ...(intl.supportedValuesOf?.('timeZone') ?? [])]
  }, [])

  const save = useMutation({
    mutationFn: () => {
      const input: TaskInput = {
        name: name.trim(),
        kind,
        connectionId: isApiRun ? collectionId : connectionId,
        database: isApiRun ? null : database.trim() || null,
        options: isApiRun
          ? { collectionId, folderId: folderId || null, environmentId: environmentId || null, datasetId: datasetId || null, stopOnFailure }
          : kind === 'backup' ? { tables: allTables ? [] : [...tables], includeData, compress } : { sql },
        cron,
        timezone: timezone.trim() || 'UTC',
        enabled,
        retention: Number.parseInt(retention, 10) || 7,
      }
      return task ? tasksApi.update(task.id, input) : tasksApi.create(input)
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ['tasks'] })
      onDone()
    },
    onError: (e) => setError(errorMessage(e)),
  })

  const setPreset = (p: SchedulePreset) => setSchedule((s) => ({ ...s, preset: p, custom: p === 'custom' ? toCron(s) : s.custom }))
  const toggleTable = (n: string) => setTables((prev) => {
    const next = new Set(prev)
    if (next.has(n)) next.delete(n)
    else next.add(n)
    return next
  })
  const valid = !!name.trim() && !previewQ.isError && (isApiRun
    ? !!collectionId
    : !!connectionId && (kind === 'backup' ? allTables || tables.size > 0 : !!sql.trim()))

  return (
    <form
      className="flex flex-col gap-3 flex-1 min-h-0 overflow-y-auto pr-1 text-xs"
      onSubmit={(e) => { e.preventDefault(); if (valid) save.mutate() }}
    >
      <div className="grid grid-cols-2 gap-3">
        <Field label={t('tasks.name')}>
          <Input value={name} onChange={(e) => setName(e.target.value)} className="h-8 text-xs" maxLength={200} autoFocus />
        </Field>
        <Field label={t('tasks.kind')}>
          <Tabs value={kind} onValueChange={(v) => setKind(v as TaskKind)}>
            <TabsList className="h-8">
              <TabsTrigger value="backup" className="text-xs px-3">{t('tasks.kind.backup')}</TabsTrigger>
              <TabsTrigger value="sql" className="text-xs px-3" disabled={!!conn && !canRunSql(conn)}>{t('tasks.kind.sql')}</TabsTrigger>
              <TabsTrigger value="api_run" className="text-xs px-3">{t('tasks.kind.api_run')}</TabsTrigger>
            </TabsList>
          </Tabs>
        </Field>
        {!isApiRun && (
          <>
            <Field label={t('tasks.connection')}>
              <Select className={selectClass} value={connectionId} onValueChange={(v) => { setConnectionId(v); setTables(new Set()) }}>
                <option value="">{t('tasks.pickConnection')}</option>
                {connections.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
              </Select>
            </Field>
            <Field label={t('tasks.database')}>
              <Input value={database} onChange={(e) => setDatabase(e.target.value)} placeholder={conn?.database ?? t('tasks.databaseDefault')} className="h-8 text-xs" />
            </Field>
          </>
        )}
      </div>

      {isApiRun ? (
        <fieldset className="border border-border rounded-md p-3 flex flex-col gap-2">
          <legend className="px-1 text-[11px] font-medium text-text-muted">{t('tasks.apiOptions')}</legend>
          <div className="grid grid-cols-2 gap-3">
            <Field label={t('tasks.collection')}>
              <Select className={selectClass} value={collectionId} onValueChange={pickCollection}>
                <option value="">{t('tasks.pickCollection')}</option>
                {collections.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
              </Select>
            </Field>
            <Field label={t('tasks.folder')}>
              <Select className={selectClass} value={folderId} onValueChange={setFolderId} disabled={!collectionId}>
                <option value="">{t('tasks.wholeCollection')}</option>
                {folders.map(({ folder, depth }) => (
                  <option key={folder.id} value={folder.id}>{`${'\u00a0\u00a0'.repeat(depth)}${folder.name}`}</option>
                ))}
              </Select>
            </Field>
            <Field label={t('tasks.environment')}>
              <Select className={selectClass} value={environmentId} onValueChange={setEnvironmentId} disabled={!collectionId}>
                <option value="">{t('tasks.noEnvironment')}</option>
                {environments.map((e) => <option key={e.id} value={e.id}>{e.name}</option>)}
              </Select>
            </Field>
            <Field label={t('tasks.dataset')}>
              <Select className={selectClass} value={datasetId} onValueChange={setDatasetId} disabled={!collectionId}>
                <option value="">{t('tasks.noDataset')}</option>
                {datasets.map((d) => <option key={d.id} value={d.id}>{d.name}</option>)}
              </Select>
            </Field>
          </div>
          <label className="flex items-center gap-1.5 cursor-pointer">
            <Checkbox checked={stopOnFailure} onCheckedChange={(v) => setStopOnFailure(v === true)} />{t('tasks.stopOnFailure')}
          </label>
          <p className="text-[11px] text-text-muted">{t('tasks.apiRunHint')}</p>
        </fieldset>
      ) : kind === 'backup' ? (
        <fieldset className="border border-border rounded-md p-3 flex flex-col gap-2">
          <legend className="px-1 text-[11px] font-medium text-text-muted">{t('tasks.backupOptions')}</legend>
          <div className="flex items-center gap-4 flex-wrap">
            <label className="flex items-center gap-1.5 cursor-pointer"><Checkbox checked={allTables} onCheckedChange={(v) => setAllTables(v === true)} />{t('tasks.allTables')}</label>
            <label className="flex items-center gap-1.5 cursor-pointer"><Checkbox checked={includeData} onCheckedChange={(v) => setIncludeData(v === true)} />{t('tasks.includeData')}</label>
            <label className="flex items-center gap-1.5 cursor-pointer"><Checkbox checked={compress} onCheckedChange={(v) => setCompress(v === true)} />{t('tasks.compress')}</label>
          </div>
          {!allTables && (
            <div className="border border-border rounded-md grid grid-cols-2 md:grid-cols-3 gap-x-3 p-2 max-h-40 overflow-y-auto">
              {schemaQ.isLoading && <span className="text-text-muted flex items-center gap-1"><Loader2 className="h-3 w-3 animate-spin" />{t('common.loading')}</span>}
              {schemaQ.error && <span className="text-destructive col-span-full">{errorMessage(schemaQ.error)}</span>}
              {tableNames.map((n) => (
                <label key={n} className="flex items-center gap-1.5 py-0.5 cursor-pointer min-w-0">
                  <Checkbox checked={tables.has(n)} onCheckedChange={() => toggleTable(n)} />
                  <span className="font-mono truncate">{n}</span>
                </label>
              ))}
            </div>
          )}
        </fieldset>
      ) : (
        <Field label={t('tasks.sql')}>
          <textarea
            value={sql}
            onChange={(e) => setSql(e.target.value)}
            rows={6}
            spellCheck={false}
            placeholder="DELETE FROM sessions WHERE expires_at < CURRENT_TIMESTAMP;"
            className="w-full rounded-md border border-input bg-background px-2 py-1.5 font-mono text-xs focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
          />
        </Field>
      )}

      <fieldset className="border border-border rounded-md p-3 flex flex-col gap-2">
        <legend className="px-1 text-[11px] font-medium text-text-muted">{t('tasks.schedule')}</legend>
        <div className="flex items-center gap-2 flex-wrap">
          <Select className={selectClass} value={schedule.preset} onValueChange={(v) => setPreset(v as SchedulePreset)}>
            {(['hourly', 'daily', 'weekdays', 'weekly', 'monthly', 'custom'] as const).map((p) => (
              <option key={p} value={p}>{t(`tasks.preset.${p}`)}</option>
            ))}
          </Select>
          {schedule.preset === 'weekly' && (
            <Select className={selectClass} value={schedule.weekday} onValueChange={(v) => setSchedule({ ...schedule, weekday: Number(v) })}>
              {[1, 2, 3, 4, 5, 6, 0].map((d) => <option key={d} value={d}>{weekdayName(d, locale)}</option>)}
            </Select>
          )}
          {schedule.preset === 'monthly' && (
            <Select className={selectClass} value={schedule.monthDay} onValueChange={(v) => setSchedule({ ...schedule, monthDay: Number(v) })}>
              {Array.from({ length: 28 }, (_, i) => i + 1).map((d) => <option key={d} value={d}>{d}</option>)}
            </Select>
          )}
          {schedule.preset === 'hourly' && (
            <label className="flex items-center gap-1.5">
              {t('tasks.atMinute')}
              <Input
                type="number" min={0} max={59} className="h-8 w-16 text-xs"
                value={Number(schedule.time.slice(3))}
                onChange={(e) => setSchedule({ ...schedule, time: `00:${String(Math.min(59, Math.max(0, Number(e.target.value) || 0))).padStart(2, '0')}` })}
              />
            </label>
          )}
          {schedule.preset !== 'hourly' && schedule.preset !== 'custom' && (
            <Input type="time" value={schedule.time} onChange={(e) => setSchedule({ ...schedule, time: e.target.value || '00:00' })} className="h-8 w-28 text-xs" />
          )}
          {schedule.preset === 'custom' && (
            <Input
              value={schedule.custom} onChange={(e) => setSchedule({ ...schedule, custom: e.target.value })}
              placeholder="*/15 8-18 * * 1-5" className="h-8 w-48 font-mono text-xs"
            />
          )}
          <label className="flex items-center gap-1.5 ml-auto">
            {t('tasks.timezone')}
            <Input list="tasks-timezones" value={timezone} onChange={(e) => setTimezone(e.target.value)} className="h-8 w-44 text-xs" />
            <datalist id="tasks-timezones">{timeZones.map((z) => <option key={z} value={z} />)}</datalist>
          </label>
        </div>
        <div className="text-[11px] text-text-muted">
          <span className="font-medium text-foreground">{description ?? <code className="font-mono">{cron}</code>}</span>
          {previewQ.isError && <span className="text-destructive ml-2">{errorMessage(previewQ.error)}</span>}
          {previewQ.data && previewQ.data.nextRuns.length > 0 && (
            <span className="ml-2">
              {t('tasks.nextRuns')} {previewQ.data.nextRuns.slice(0, 3).map((r) => new Date(r).toLocaleString(locale, { dateStyle: 'short', timeStyle: 'short' })).join(' · ')}
            </span>
          )}
        </div>
      </fieldset>

      <div className="flex items-center gap-4 flex-wrap">
        {(kind === 'backup' || isApiRun) && (
          <label className="flex items-center gap-1.5">
            {t('tasks.retention')}
            <Input type="number" min={1} max={1000} value={retention} onChange={(e) => setRetention(e.target.value)} className="h-8 w-20 text-xs" />
          </label>
        )}
        <label className="flex items-center gap-1.5 cursor-pointer">
          <Switch checked={enabled} onCheckedChange={setEnabled} />{t('tasks.enabled')}
        </label>
      </div>

      {error && <p className="text-destructive flex items-center gap-1.5"><AlertCircle className="h-3.5 w-3.5 shrink-0" />{error}</p>}
      <div className="flex justify-end gap-2 mt-auto pt-2">
        <Button type="button" variant="ghost" size="sm" className="h-8" onClick={onDone}>{t('common.cancel')}</Button>
        <Button type="submit" size="sm" className="h-8 gap-1.5" disabled={!valid || save.isPending}>
          {save.isPending && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
          {t('tasks.save')}
        </Button>
      </div>
    </form>
  )
}

function Field({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <label className="flex flex-col gap-1">
      <span className="text-[11px] font-medium text-text-muted">{label}</span>
      {children}
    </label>
  )
}

function RunList({ task }: { task: ScheduledTask }) {
  const { t } = useI18n()
  const fmt = useFormatDate()
  const [error, setError] = useState('')
  const { data, isLoading } = useQuery({
    queryKey: ['task-runs', task.id],
    queryFn: () => tasksApi.runs(task.id),
    refetchInterval: (q) => (q.state.data?.runs.some((r) => r.status === 'running') ? 2000 : 15_000),
  })
  const runs = data?.runs ?? []
  const download = async (run: TaskRun) => {
    setError('')
    try {
      await downloadRun(run)
    } catch (e) {
      setError(errorMessage(e))
    }
  }

  return (
    <div className="flex flex-col gap-2 flex-1 min-h-0 text-xs">
      {error && <p className="text-destructive flex items-center gap-1.5"><AlertCircle className="h-3.5 w-3.5 shrink-0" />{error}</p>}
      <div className="flex-1 min-h-0 overflow-y-auto border border-border rounded-md divide-y divide-border">
        {isLoading && <p className="p-4 text-text-muted flex items-center gap-1.5"><Loader2 className="h-3 w-3 animate-spin" />{t('common.loading')}</p>}
        {!isLoading && runs.length === 0 && <p className="p-6 text-center text-text-muted">{t('tasks.noRuns')}</p>}
        {runs.map((run) => (
          <div key={run.id} className="flex items-center gap-3 px-3 py-2">
            <StatusIcon status={run.status} />
            <div className="w-36 shrink-0">{fmt(run.startedAt)}</div>
            <Tip label={run.message ?? ''}><div className={cn('flex-1 min-w-0 truncate', run.status === 'error' && 'text-destructive')}>
              {run.message ?? (run.status === 'running' ? t('tasks.running') : '')}
            </div></Tip>
            {run.fileName && (
              <Tip label={run.fileName}><button onClick={() => void download(run)} className="flex items-center gap-1 text-primary hover:underline shrink-0">
                <Download className="h-3.5 w-3.5" />
                {formatBytes(run.sizeBytes)}
              </button></Tip>
            )}
          </div>
        ))}
      </div>
    </div>
  )
}
