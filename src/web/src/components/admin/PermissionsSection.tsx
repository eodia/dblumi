import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ChevronRight, Database, Folder, Info, Loader2, Table2 } from 'lucide-react'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { DriverIcon } from '@/components/ui/driver-icon'
import { Skeleton } from '@/components/ui/skeleton'
import { Tooltip, TooltipContent, TooltipTrigger, Tip } from '@/components/ui/tooltip'
import { adminApi } from '@/api/admin'
import { connectionsApi, schemaQuery, type SchemaTable } from '@/api/connections'
import {
  ACCESS_LEVELS,
  ADMIN_ONLY_RIGHTS,
  RIGHTS,
  permissionsApi,
  permissionsKey,
  type AccessLevel,
  type ColumnAccess,
  type ColumnRule,
  type PermissionConnection,
  type PermissionGroup,
  type PermissionsOverview,
  type Right,
  type Scope,
} from '@/api/permissions'
import { useI18n, type TranslationKey } from '@/i18n'
import { can, groupLevel, hasDatabases, inheritedLevel, ownGrant, tableScope, type Target } from '@/lib/permissions'
import { cn } from '@/lib/utils'
import { useAuthStore } from '@/stores/auth.store'
import {
  ACCESS_TEXT,
  AccessDot,
  AccessSelect,
  COLUMN_ACCESS_TEXT,
  GroupTile,
  KindChip,
  Notice,
  RIGHT_TEXT,
  fail,
  useGroupName,
} from './admin-common'
import { RowPolicyEditor } from './RowPolicyEditor'

const SQL_LEVELS = ACCESS_LEVELS
const NOSQL_LEVELS: readonly AccessLevel[] = ['none', 'read', 'write', 'ddl']
// An API collection: read lets one browse and send GET requests, write lets one edit and send anything.
const HTTP_LEVELS: readonly AccessLevel[] = ['none', 'read', 'write']
const HTTP_LABELS: Partial<Record<AccessLevel, TranslationKey>> = {
  none: 'api.perm.none',
  read: 'api.perm.read',
  write: 'api.perm.write',
}
const KIND_ORDER = { admin: 0, all: 1, custom: 2 } as const

const same = (a: string | null, b: string | null) => (a ?? '').toLowerCase() === (b ?? '').toLowerCase()
const atScope = (r: Scope, s: Scope) =>
  r.connection === s.connection && same(r.database, s.database) && same(r.schema, s.schema) && same(r.table, s.table)

/** Everything a node of the tree needs to read and change one group's grants. */
type Ctx = {
  data: PermissionsOverview
  group: PermissionGroup
  readOnly: boolean
}

function useSetData() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: permissionsApi.setData,
    onSuccess: () => qc.invalidateQueries({ queryKey: permissionsKey }),
    onError: fail,
  })
}

/** One line of the tree: chevron, icon, name, access picker. */
function NodeRow({
  depth,
  open,
  onToggle,
  icon,
  name,
  hint,
  children,
}: {
  depth: number
  open?: boolean | undefined
  onToggle?: (() => void) | undefined
  icon: React.ReactNode
  name: string
  hint?: React.ReactNode
  children: React.ReactNode
}) {
  return (
    <div
      className="flex items-center gap-2 border-b border-border-subtle py-1.5 pr-3 hover:bg-surface-raised/50"
      style={{ paddingLeft: 12 + depth * 18 }}
    >
      <button
        type="button"
        onClick={onToggle}
        disabled={!onToggle}
        className={cn('flex h-5 w-5 shrink-0 items-center justify-center rounded text-text-muted hover:text-foreground', !onToggle && 'invisible')}
        aria-expanded={open}
      >
        <ChevronRight className={cn('h-3.5 w-3.5 transition-transform', open && 'rotate-90')} />
      </button>
      {icon}
      <Tip label={name}><span className="min-w-0 flex-1 truncate text-xs">{name}</span></Tip>
      {hint}
      <div className="w-52 shrink-0">{children}</div>
    </div>
  )
}

/** The access picker of one scope, with what it inherits. */
function ScopeAccess({ ctx, target, levels, labels, label }: { ctx: Ctx; target: Target; levels: readonly AccessLevel[]; labels?: Partial<Record<AccessLevel, TranslationKey>> | undefined; label: string }) {
  const setData = useSetData()
  const own = ownGrant(ctx.data.data, ctx.group.id, target)
  // Nothing above a connection: no « Inherited » choice there.
  const atConnection = !target.database && !target.schema && !target.table
  const inherited = atConnection ? undefined : inheritedLevel(ctx.data.data, ctx.group.id, target)
  return (
    <AccessSelect
      label={label}
      value={own?.access ?? 'inherit'}
      inherited={inherited}
      levels={levels}
      labels={labels}
      disabled={ctx.readOnly || setData.isPending}
      onChange={(access) => setData.mutate({ ...target, group: ctx.group.id, access })}
    />
  )
}

function ColumnRuleRow({ ctx, scope, column, dataType }: { ctx: Ctx; scope: Scope & { table: string }; column: string; dataType: string }) {
  const { t } = useI18n()
  const qc = useQueryClient()
  const rule: ColumnRule | undefined = ctx.data.columns.find(
    (c) => c.group === ctx.group.id && atScope(c, scope) && c.column.toLowerCase() === column.toLowerCase(),
  )
  const access: ColumnAccess = rule?.access ?? 'read'
  const [mask, setMask] = useState(rule?.mask ?? "'****'")
  const save = useMutation({
    mutationFn: (v: { access: ColumnAccess; mask?: string | null }) =>
      permissionsApi.setColumn({ ...scope, group: ctx.group.id, column, access: v.access, mask: v.mask ?? null }),
    onSuccess: () => qc.invalidateQueries({ queryKey: permissionsKey }),
    onError: fail,
  })
  return (
    <div className="flex items-center gap-2 py-1 text-xs">
      <Tip label={column}><span className="w-40 truncate font-mono">{column}</span></Tip>
      <span className="w-28 truncate text-[11px] text-text-muted">{dataType}</span>
      <div className="inline-flex rounded-md border border-border-subtle p-0.5">
        {(['read', 'masked', 'hidden'] as const).map((a) => (
          <button
            key={a}
            type="button"
            disabled={ctx.readOnly || save.isPending}
            onClick={() => a !== access && save.mutate({ access: a, mask: a === 'masked' ? mask : null })}
            className={cn(
              'rounded px-2 py-0.5 text-[11px] disabled:cursor-not-allowed',
              a === access
                ? a === 'read'
                  ? 'bg-emerald-500/15 text-emerald-300 [[data-theme=light]_&]:bg-emerald-50 [[data-theme=light]_&]:text-emerald-700'
                  : a === 'masked'
                    ? 'bg-amber-500/15 text-amber-300 [[data-theme=light]_&]:bg-amber-50 [[data-theme=light]_&]:text-amber-700'
                    : 'bg-rose-500/15 text-rose-300 [[data-theme=light]_&]:bg-rose-50 [[data-theme=light]_&]:text-rose-700'
                : 'text-muted-foreground hover:text-foreground',
            )}
          >
            {t(COLUMN_ACCESS_TEXT[a])}
          </button>
        ))}
      </div>
      {access === 'masked' && (
        <Input
          value={mask}
          disabled={ctx.readOnly}
          aria-label={t('perm.column.mask')}
          placeholder="'****'"
          onChange={(e) => setMask(e.target.value)}
          onBlur={() => mask !== (rule?.mask ?? "'****'") && save.mutate({ access: 'masked', mask: mask.trim() || null })}
          className="h-7 flex-1 font-mono text-xs"
        />
      )}
    </div>
  )
}

/** The column rules and row policy of a table the group reaches `restricted`. */
function RestrictedTable({ ctx, scope, table }: { ctx: Ctx; scope: Scope & { table: string }; table: SchemaTable }) {
  const { t } = useI18n()
  const policy = ctx.data.rows.find((r) => r.group === ctx.group.id && atScope(r, scope))
  return (
    <div className="space-y-2 border-b border-border-subtle bg-background/40 py-2 pr-3" style={{ paddingLeft: 48 + 3 * 18 }}>
      <div>
        <div className="mb-1 text-[11px] font-medium uppercase tracking-wider text-text-muted">{t('perm.column.title')}</div>
        {table.columns.map((c) => (
          <ColumnRuleRow key={c.name} ctx={ctx} scope={scope} column={c.name} dataType={c.dataType} />
        ))}
      </div>
      <RowPolicyEditor
        key={policy?.id ?? 'new'}
        scope={scope}
        group={ctx.group.id}
        columns={table.columns.map((c) => c.name)}
        policy={policy}
        attributes={ctx.data.attributes}
        disabled={ctx.readOnly}
      />
    </div>
  )
}

function TableNode({ ctx, conn, database, table, depth }: { ctx: Ctx; conn: PermissionConnection; database: string | null; table: SchemaTable; depth: number }) {
  const { t } = useI18n()
  const [open, setOpen] = useState(false)
  const { schema, table: name } = tableScope(conn.driver, table)
  const target = { connection: conn.id, database, schema, table: name }
  const effective = groupLevel(ctx.data.data, ctx.group.id, target)
  const restricted = effective === 'restricted'
  const rules =
    ctx.data.columns.filter((c) => c.group === ctx.group.id && atScope(c, target)).length +
    ctx.data.rows.filter((r) => r.group === ctx.group.id && atScope(r, target)).length
  return (
    <>
      <NodeRow
        depth={depth}
        open={open && restricted}
        onToggle={restricted ? () => setOpen((o) => !o) : undefined}
        icon={<Table2 className="h-3.5 w-3.5 shrink-0 text-text-muted" />}
        name={name}
        hint={
          restricted && rules > 0 ? (
            <span className="rounded bg-amber-500/15 px-1.5 py-0.5 text-[10px] text-amber-300 [[data-theme=light]_&]:bg-amber-50 [[data-theme=light]_&]:text-amber-700">
              {t(rules === 1 ? 'perm.rulesCount.one' : 'perm.rulesCount.other', { count: rules })}
            </span>
          ) : undefined
        }
      >
        <ScopeAccess ctx={ctx} target={target} levels={SQL_LEVELS} label={name} />
      </NodeRow>
      {open && restricted && <RestrictedTable ctx={ctx} scope={target} table={table} />}
    </>
  )
}

function SchemaNode({ ctx, conn, database, schema, tables, depth }: {
  ctx: Ctx; conn: PermissionConnection; database: string | null; schema: string; tables: SchemaTable[]; depth: number
}) {
  const [open, setOpen] = useState(false)
  return (
    <>
      <NodeRow
        depth={depth}
        open={open}
        onToggle={() => setOpen((o) => !o)}
        icon={<Folder className="h-3.5 w-3.5 shrink-0 text-text-muted" />}
        name={schema}
      >
        <ScopeAccess ctx={ctx} target={{ connection: conn.id, database, schema, table: null }} levels={SQL_LEVELS} label={schema} />
      </NodeRow>
      {open && tables.map((tb) => <TableNode key={tb.name} ctx={ctx} conn={conn} database={database} table={tb} depth={depth + 1} />)}
    </>
  )
}

/** Schemas and tables of one database (or of the connection when it has no database level). */
function SchemaContent({ ctx, conn, database, depth }: { ctx: Ctx; conn: PermissionConnection; database: string | null; depth: number }) {
  const { t } = useI18n()
  const { data, isLoading, error } = useQuery({ ...schemaQuery(conn.id, database), staleTime: 60_000 })
  if (isLoading) {
    return (
      <div className="flex items-center gap-2 border-b border-border-subtle py-2 text-xs text-muted-foreground" style={{ paddingLeft: 12 + depth * 18 + 28 }}>
        <Loader2 className="h-3 w-3 animate-spin" />
        {t('common.loading')}
      </div>
    )
  }
  if (error) {
    return (
      <div className="border-b border-border-subtle py-2 text-xs text-destructive" style={{ paddingLeft: 12 + depth * 18 + 28 }}>
        {error.message}
      </div>
    )
  }
  const tables = data?.tables ?? []
  const bySchema = new Map<string | null, SchemaTable[]>()
  for (const tb of tables) {
    const { schema } = tableScope(conn.driver, tb)
    bySchema.set(schema, [...(bySchema.get(schema) ?? []), tb])
  }
  if (tables.length === 0) {
    return (
      <div className="border-b border-border-subtle py-2 text-xs text-muted-foreground" style={{ paddingLeft: 12 + depth * 18 + 28 }}>
        {t('perm.noTables')}
      </div>
    )
  }
  if (bySchema.size === 1 && bySchema.has(null)) {
    return <>{tables.map((tb) => <TableNode key={tb.name} ctx={ctx} conn={conn} database={database} table={tb} depth={depth} />)}</>
  }
  return (
    <>
      {[...bySchema.entries()]
        .sort(([a], [b]) => (a ?? '').localeCompare(b ?? ''))
        .map(([schema, list]) =>
          schema === null ? (
            list.map((tb) => <TableNode key={tb.name} ctx={ctx} conn={conn} database={database} table={tb} depth={depth} />)
          ) : (
            <SchemaNode key={schema} ctx={ctx} conn={conn} database={database} schema={schema} tables={list} depth={depth} />
          ),
        )}
    </>
  )
}

function DatabaseNode({ ctx, conn, database, depth }: { ctx: Ctx; conn: PermissionConnection; database: string; depth: number }) {
  const [open, setOpen] = useState(false)
  return (
    <>
      <NodeRow
        depth={depth}
        open={open}
        onToggle={() => setOpen((o) => !o)}
        icon={<Database className="h-3.5 w-3.5 shrink-0 text-text-muted" />}
        name={database}
      >
        <ScopeAccess ctx={ctx} target={{ connection: conn.id, database, schema: null, table: null }} levels={SQL_LEVELS} label={database} />
      </NodeRow>
      {open && <SchemaContent ctx={ctx} conn={conn} database={database} depth={depth + 1} />}
    </>
  )
}

function DatabaseList({ ctx, conn, depth }: { ctx: Ctx; conn: PermissionConnection; depth: number }) {
  const { t } = useI18n()
  const { data, isLoading, error } = useQuery({
    queryKey: ['databases', conn.id],
    queryFn: () => connectionsApi.databases(conn.id),
    staleTime: 60_000,
  })
  if (isLoading || error) {
    return (
      <div className={cn('flex items-center gap-2 border-b border-border-subtle py-2 text-xs', error ? 'text-destructive' : 'text-muted-foreground')} style={{ paddingLeft: 12 + depth * 18 + 28 }}>
        {error ? error.message : <><Loader2 className="h-3 w-3 animate-spin" />{t('common.loading')}</>}
      </div>
    )
  }
  return <>{(data?.databases ?? []).map((db) => <DatabaseNode key={db} ctx={ctx} conn={conn} database={db} depth={depth} />)}</>
}

function ConnectionNode({ ctx, conn }: { ctx: Ctx; conn: PermissionConnection }) {
  const { t } = useI18n()
  const [open, setOpen] = useState(false)
  const target = { connection: conn.id, database: null, schema: null, table: null }
  const finer = ctx.data.data.filter((g) => g.group === ctx.group.id && g.connection === conn.id && (g.database || g.schema || g.table)).length
  if (conn.driver === 'http') {
    return (
      <NodeRow depth={0} icon={<DriverIcon driver={conn.driver} className="h-4 w-4 shrink-0" />} name={conn.name}>
        <ScopeAccess ctx={ctx} target={target} levels={HTTP_LEVELS} labels={HTTP_LABELS} label={conn.name} />
      </NodeRow>
    )
  }
  return (
    <>
      <NodeRow
        depth={0}
        open={open}
        onToggle={conn.isSql ? () => setOpen((o) => !o) : undefined}
        icon={<DriverIcon driver={conn.driver} className="h-4 w-4 shrink-0" />}
        name={conn.name}
        hint={
          !conn.isSql ? (
            <Tooltip>
              <TooltipTrigger asChild>
                <span className="flex items-center gap-1 text-[10px] text-text-muted">
                  <Info className="h-3 w-3" />
                  {t('perm.connectionOnly')}
                </span>
              </TooltipTrigger>
              <TooltipContent className="max-w-xs">{t('perm.noSqlNote')}</TooltipContent>
            </Tooltip>
          ) : finer > 0 ? (
            <span className="text-[10px] text-text-muted">{t(finer === 1 ? 'perm.finerCount.one' : 'perm.finerCount.other', { count: finer })}</span>
          ) : undefined
        }
      >
        <ScopeAccess ctx={ctx} target={target} levels={conn.isSql ? SQL_LEVELS : NOSQL_LEVELS} label={conn.name} />
      </NodeRow>
      {open && conn.isSql && (hasDatabases(conn.driver) ? <DatabaseList ctx={ctx} conn={conn} depth={1} /> : <SchemaContent ctx={ctx} conn={conn} database={null} depth={1} />)}
    </>
  )
}

/** What a group reaches, in a few words: « 2 connexions · 3 règles fines ». */
function useGroupSummary(data: PermissionsOverview) {
  const { t } = useI18n()
  return (g: PermissionGroup) => {
    if (g.kind === 'admin') return t('perm.summary.admin')
    const conns = new Set(data.data.filter((d) => d.group === g.id && d.access !== 'none').map((d) => d.connection)).size
    const rights = data.rights.filter((r) => r.group === g.id).length
    const parts = [conns ? t(conns === 1 ? 'perm.summary.connections.one' : 'perm.summary.connections.other', { count: conns }) : t('perm.summary.noAccess')]
    if (rights) parts.push(t(rights === 1 ? 'perm.summary.rights.one' : 'perm.summary.rights.other', { count: rights }))
    return parts.join(' · ')
  }
}

function DataTab({ data, memberCounts }: { data: PermissionsOverview; memberCounts: Map<string, number> | undefined }) {
  const { t } = useI18n()
  const groupName = useGroupName()
  const summary = useGroupSummary(data)
  const groups = [...data.groups].sort((a, b) => KIND_ORDER[a.kind] - KIND_ORDER[b.kind] || a.name.localeCompare(b.name))
  const [selected, setSelected] = useState<string>(() => groups.find((g) => g.kind !== 'admin')?.id ?? groups[0]?.id ?? '')
  const group = groups.find((g) => g.id === selected) ?? groups[0]
  if (!group) return null
  const ctx: Ctx = { data, group, readOnly: group.kind === 'admin' }
  const members = memberCounts?.get(group.id)

  return (
    <div className="flex min-h-0 flex-1">
      <div className="w-64 shrink-0 overflow-y-auto border-r border-border-subtle bg-surface">
        {groups.map((g) => (
          <button
            key={g.id}
            type="button"
            onClick={() => setSelected(g.id)}
            className={cn(
              'flex w-full items-center gap-2.5 border-b border-border-subtle px-3 py-2.5 text-left transition-colors',
              g.id === group.id ? 'bg-primary/10' : 'hover:bg-surface-raised/60',
            )}
          >
            <GroupTile kind={g.kind} color={g.color} />
            <div className="min-w-0 flex-1">
              <div className="truncate text-xs font-medium">{groupName(g)}</div>
              <div className="truncate text-[11px] text-muted-foreground">{summary(g)}</div>
            </div>
          </button>
        ))}
      </div>

      <div className="min-w-0 flex-1 overflow-y-auto">
        <div className="flex items-center gap-3 border-b border-border-subtle px-4 py-3">
          <GroupTile kind={group.kind} color={group.color} className="h-9 w-9" />
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-2">
              <h2 className="truncate text-sm font-semibold">{groupName(group)}</h2>
              <KindChip kind={group.kind} />
            </div>
            <p className="truncate text-xs text-muted-foreground">
              {group.description ?? summary(group)}
              {members !== undefined && <> · {t(members === 1 ? 'perm.members.one' : 'perm.members.other', { count: members })}</>}
            </p>
          </div>
        </div>

        <div className="space-y-2 px-4 py-3">
          {group.kind === 'admin' && <Notice>{t('perm.adminNote')}</Notice>}
          {group.kind === 'all' && <Notice tone="warn">{t('perm.allNote')}</Notice>}
          <Notice>
            <span className="font-medium">{t('perm.howTitle')}</span> {t('perm.howText')}
          </Notice>
        </div>

        {group.kind !== 'admin' && (
          <div className="border-t border-border-subtle">
            <div className="flex items-center gap-2 border-b border-border-subtle bg-surface px-3 py-1.5 text-[10px] font-medium uppercase tracking-wider text-text-muted">
              <span className="flex-1 pl-7">{t('perm.scope')}</span>
              <span className="w-52 shrink-0">{t('perm.access')}</span>
            </div>
            {data.connections.map((c) => (
              <ConnectionNode key={`${group.id}-${c.id}`} ctx={ctx} conn={c} />
            ))}
            {data.connections.length === 0 && <p className="p-6 text-sm text-muted-foreground">{t('perm.noConnections')}</p>}
          </div>
        )}

        <div className="flex flex-wrap items-center gap-x-4 gap-y-1 px-4 py-3 text-[11px] text-muted-foreground">
          {ACCESS_LEVELS.map((a) => (
            <span key={a} className="flex items-center gap-1.5">
              <AccessDot access={a} />
              <span className="font-medium text-foreground">{t(ACCESS_TEXT[a])}</span>
              {t(`perm.access.${a}.help` as Parameters<typeof t>[0])}
            </span>
          ))}
        </div>
      </div>
    </div>
  )
}

function RightsTab({ data }: { data: PermissionsOverview }) {
  const { t } = useI18n()
  const qc = useQueryClient()
  const groupName = useGroupName()
  const user = useAuthStore((s) => s.user)
  const hydrate = useAuthStore((s) => s.hydrate)
  const groups = [...data.groups].sort((a, b) => KIND_ORDER[a.kind] - KIND_ORDER[b.kind] || a.name.localeCompare(b.name))
  const has = (g: string, r: Right) => data.rights.some((x) => x.group === g && x.right === r)
  const toggle = useMutation({
    mutationFn: ({ group, right, on }: { group: string; right: Right; on: boolean }) => permissionsApi.setRight(group, right, on),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: permissionsKey })
      void hydrate()
    },
    onError: fail,
  })
  return (
    <div className="min-h-0 flex-1 overflow-auto">
      <div className="px-4 py-3">
        <Notice>{t('perm.rightsNote')}</Notice>
      </div>
      <table className="w-full border-collapse text-xs">
        <thead>
          <tr className="border-y border-border-subtle bg-surface text-left">
            <th className="sticky left-0 bg-surface px-4 py-2 font-medium text-text-muted">{t('admin.groups')}</th>
            {RIGHTS.map((r) => (
              <th key={r} className="px-2 py-2 text-center font-medium">
                <Tooltip>
                  <TooltipTrigger asChild>
                    <span className="cursor-help border-b border-dotted border-text-muted">{t(RIGHT_TEXT[r].label)}</span>
                  </TooltipTrigger>
                  <TooltipContent className="max-w-xs">{t(RIGHT_TEXT[r].help)}</TooltipContent>
                </Tooltip>
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {groups.map((g) => (
            <tr key={g.id} className="border-b border-border-subtle hover:bg-surface-raised/50">
              <td className="sticky left-0 bg-background px-4 py-2">
                <div className="flex items-center gap-2">
                  <GroupTile kind={g.kind} color={g.color} className="h-6 w-6 [&_svg]:h-3 [&_svg]:w-3" />
                  <span className="font-medium">{groupName(g)}</span>
                </div>
              </td>
              {RIGHTS.map((r) => {
                const adminOnly = ADMIN_ONLY_RIGHTS.includes(r) && !user?.isAdmin
                const checked = g.kind === 'admin' || has(g.id, r)
                return (
                  <td key={r} className="px-2 py-2 text-center">
                    <Tip label={adminOnly ? t('perm.adminOnlyRight') : undefined}><Checkbox
                      checked={checked}
                      disabled={g.kind === 'admin' || adminOnly || toggle.isPending}
                      aria-label={`${groupName(g)} · ${t(RIGHT_TEXT[r].label)}`}
                      onCheckedChange={(v) => toggle.mutate({ group: g.id, right: r, on: v === true })}
                      className="mx-auto"
                    /></Tip>
                  </td>
                )
              })}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  )
}

/** Admin › Permissions: data access per group, and the groups' admin rights. */
export function PermissionsSection() {
  const { t } = useI18n()
  const user = useAuthStore((s) => s.user)
  const canRights = can(user, 'manage_permissions')
  const canUsers = can(user, 'manage_users')
  const [tab, setTab] = useState<'data' | 'rights'>('data')
  const { data, isLoading, error } = useQuery({ queryKey: permissionsKey, queryFn: permissionsApi.overview })
  const { data: groupsData } = useQuery({ queryKey: ['admin', 'groups'], queryFn: adminApi.listGroups, enabled: canUsers })
  const memberCounts = groupsData ? new Map(groupsData.groups.map((g) => [g.id, g.memberCount])) : undefined

  if (isLoading) {
    return (
      <div className="space-y-2 p-4">
        {[...Array(5)].map((_, i) => <Skeleton key={i} className="h-10 w-full" />)}
      </div>
    )
  }
  if (error || !data) return <p className="p-6 text-sm text-destructive">{error?.message}</p>

  return (
    <div className="flex h-full min-h-0 flex-col">
      {canRights && (
        <div className="flex shrink-0 items-center gap-1 border-b border-border-subtle px-3 py-1.5">
          {(['data', 'rights'] as const).map((id) => (
            <button
              key={id}
              type="button"
              onClick={() => setTab(id)}
              className={cn(
                'rounded-md px-3 py-1 text-xs font-medium transition-colors',
                tab === id ? 'bg-surface-overlay text-foreground' : 'text-muted-foreground hover:text-foreground',
              )}
            >
              {id === 'data' ? t('perm.tab.data') : t('perm.tab.rights')}
            </button>
          ))}
        </div>
      )}
      {tab === 'data' || !canRights ? <DataTab data={data} memberCounts={memberCounts} /> : <RightsTab data={data} />}
    </div>
  )
}
