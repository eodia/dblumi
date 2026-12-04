import { useEffect, useState, type CSSProperties, type ReactNode } from 'react'
import { useQueryClient, useMutation, useQuery } from '@tanstack/react-query'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from '@/components/ui/dialog'
import {
  Sidebar,
  SidebarContent,
  SidebarGroup,
  SidebarGroupContent,
  SidebarGroupLabel,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarProvider,
} from '@/components/ui/sidebar'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { Tabs, TabsList, TabsTrigger, TabsContent } from '@/components/ui/tabs'
import { CheckCircle, XCircle, Loader2, Link2, FormInput, Copy, Check, ChevronRight, Upload } from 'lucide-react'
import { ConnectionGlyph, DriverIcon } from '@/components/ui/driver-icon'
import { IconPicker } from '@/components/ui/look'
import { ComboboxChips } from '@/components/ui/combobox-chips'
import { connectionsApi, type Connection, type CreateConnectionInput, type DbDriver } from '@/api/connections'
import { sharingApi } from '@/api/sharing'
import { useAuthStore } from '@/stores/auth.store'
import { canManageConnection } from '@/lib/permissions'
import { useI18n, type TranslationKey } from '@/i18n'
import { DEFAULT_PORTS, DRIVER_LABELS, supportsSsh } from '@/lib/drivers'
import { SshSection, initialSshForm, sshPayload } from './SshSection'
import { cn, copyText } from '@/lib/utils'
import { ApiCollectionForm } from '@/components/api/ApiCollectionDialog'
import { ImportPanel } from '@/components/api/ImportDialog'
import { Tip } from '@/components/ui/tooltip'

type Props = {
  open: boolean
  onClose: () => void
  editing: Connection | null | undefined
  initialSection?: ConnectionSection | undefined
}


export const ENVIRONMENTS = ['prod', 'staging', 'dev', 'local'] as const

export function envBadgeStyle(env: string): string {
  switch (env.toLowerCase()) {
    case 'prod': return 'bg-destructive/15 text-destructive border-destructive/30'
    case 'staging': return 'bg-warning/15 text-warning border-warning/30'
    case 'dev': return 'bg-primary/15 text-primary border-primary/30'
    case 'local': return 'bg-muted text-muted-foreground border-border'
    default: return 'bg-muted text-muted-foreground border-border'
  }
}

const DRIVERS: DbDriver[] = ['postgresql', 'mysql', 'oracle', 'mssql', 'sqlite', 'trino', 'snowflake', 'mongodb', 'redis']

/** Options without their empty entries (a cleared Warehouse field). */
function filledOptions(options: Record<string, string> | null | undefined): Record<string, string> {
  return Object.fromEntries(Object.entries(options ?? {}).map(([k, v]) => [k, v.trim()]).filter(([, v]) => v))
}

const isMongoUri = (host: string | undefined) => !!host && /^mongodb(\+srv)?:\/\//i.test(host.trim())
const isRedisUrl = (host: string | undefined) => !!host && /^rediss?:\/\//i.test(host.trim())

const MONGO_URI = /^(mongodb(?:\+srv)?):\/\/(.*)$/is

/**
 * mongodb:// and mongodb+srv:// strings. `new URL()` rejects multi-host URIs,
 * hence the manual parse. A single plain host is split into host + port; anything
 * else (SRV, replica set, options) stays a credential-free URI in the host field.
 */
function parseMongoConnectionString(raw: string): Partial<CreateConnectionInput> | null {
  const m = raw.match(MONGO_URI)
  if (!m) return null
  const scheme = m[1]!.toLowerCase()
  const rest = m[2] ?? ''
  const queryAt = rest.indexOf('?')
  const query = queryAt === -1 ? '' : rest.slice(queryAt)
  const beforeQuery = queryAt === -1 ? rest : rest.slice(0, queryAt)
  // Hosts never contain '@': credentials end at the LAST one, so a password
  // with an unescaped '@' or '/' is still split out whole.
  const at = beforeQuery.lastIndexOf('@')
  const userinfo = at === -1 ? '' : beforeQuery.slice(0, at)
  const hostPath = beforeQuery.slice(at + 1)
  const slash = hostPath.indexOf('/')
  const hosts = slash === -1 ? hostPath : hostPath.slice(0, slash)
  const rawDb = slash === -1 ? '' : hostPath.slice(slash + 1)
  const sep = userinfo.indexOf(':')
  const user = sep === -1 ? userinfo : userinfo.slice(0, sep)
  const pass = sep === -1 ? '' : userinfo.slice(sep + 1)
  if (!hosts) return null
  const decode = (v: string) => { try { return decodeURIComponent(v) } catch { return v } }
  const params = new URLSearchParams(query.replace(/^\?/, ''))
  const database = decode(rawDb)
  // A URI authenticates against its path database: keep that once the path
  // becomes the "database" field.
  if (database && user && !params.has('authSource')) params.set('authSource', database)
  const ssl = scheme === 'mongodb+srv' || params.get('tls') === 'true' || params.get('ssl') === 'true'
  params.delete('tls')
  params.delete('ssl')

  const single = hosts.match(/^([^,:[\]]+|\[[^\]]+\])(?::(\d+))?$/)
  const plain = scheme === 'mongodb' && single && [...params.keys()].length === 0
  const qs = params.toString()
  return {
    driver: 'mongodb',
    host: plain ? single[1]!.replace(/^\[|\]$/g, '') : `${scheme}://${hosts}/${qs ? `?${qs}` : ''}`,
    port: plain && single[2] ? Number(single[2]) : 27017,
    database,
    username: decode(user),
    password: decode(pass),
    ssl,
  }
}

/** snowflake://user:pass@account/database/schema?warehouse=WH&role=ROLE (the SQLAlchemy form). */
function parseSnowflakeConnectionString(url: URL): Partial<CreateConnectionInput> {
  const decode = (v: string) => { try { return decodeURIComponent(v) } catch { return v } }
  const options: Record<string, string> = {}
  const warehouse = url.searchParams.get('warehouse')
  const role = url.searchParams.get('role')
  if (warehouse) options['warehouse'] = warehouse
  if (role) options['role'] = role
  return {
    driver: 'snowflake',
    host: url.hostname,
    database: decode(url.pathname.replace(/^\/+|\/+$/g, '')),
    username: decode(url.username),
    password: decode(url.password),
    ssl: true,
    options,
  }
}

// ── Parse connection string ─────────────────────
// Supports: postgresql://user:pass@host:port/db?sslmode=require
//           mysql://user:pass@host:port/db
//           sqlserver://user:pass@host:port/db (also mssql://)
//           trino://user@host:port/catalog/schema?ssl=true  (password optional)
//           snowflake://user:pass@account/db/schema?warehouse=WH&role=ROLE
//           mongodb://user:pass@host:port/db, mongodb+srv://user:pass@cluster/db?opts
//           redis://[user:]pass@host:port/0, rediss:// for TLS
function parseConnectionString(raw: string): Partial<CreateConnectionInput> | null {
  const trimmed = raw.trim()
  if (!trimmed.includes('://')) return null
  if (/^mongodb(\+srv)?:\/\//i.test(trimmed)) return parseMongoConnectionString(trimmed)

  try {
    // Handle postgres:// alias
    const normalized = trimmed.replace(/^postgres:\/\//, 'postgresql://')
    const url = new URL(normalized)

    if (url.protocol === 'snowflake:') return parseSnowflakeConnectionString(url)
    if (url.protocol === 'redis:' || url.protocol === 'rediss:') {
      return {
        driver: 'redis',
        host: url.hostname,
        port: url.port ? Number(url.port) : 6379,
        database: url.pathname.replace(/^\//, '') || '0',
        username: decodeURIComponent(url.username),
        password: decodeURIComponent(url.password),
        ssl: url.protocol === 'rediss:',
      }
    }

    let driver: DbDriver = 'postgresql'
    if (url.protocol === 'mysql:') driver = 'mysql'
    else if (url.protocol === 'sqlserver:' || url.protocol === 'mssql:') driver = 'mssql'
    else if (url.protocol === 'trino:' || url.protocol === 'trinos:') driver = 'trino'
    else if (url.protocol !== 'postgresql:') return null

    const defaultPort = DEFAULT_PORTS[driver] ?? 5432
    // Trino has no `sslmode` param: TLS just means an https coordinator, carried
    // by `ssl=true`. `trinos:` is still accepted as a legacy input form.
    const ssl =
      url.protocol === 'trinos:' ||
      url.searchParams.get('sslmode') === 'require' ||
      url.searchParams.get('ssl') === 'true'

    // Trino: the path holds the target as "catalog" or "catalog/schema" — keep it verbatim.
    const path = url.pathname.replace(/^\//, '')

    return {
      driver,
      host: url.hostname,
      port: url.port ? Number(url.port) : defaultPort,
      database: driver === 'trino' ? path : path || (driver === 'postgresql' ? 'postgres' : ''),
      username: decodeURIComponent(url.username),
      password: decodeURIComponent(url.password),
      ssl,
    }
  } catch {
    return null
  }
}

/** Which form the connection dialog shows: a database driver, an API collection (`http`) or an import. */
export type ConnectionSection = DbDriver | 'import'

/**
 * The connection dialog: a sidebar of connection kinds (database drivers, API collection,
 * import) and the form of the selected one. Editing keeps to the kind of the edited connection.
 */
export function ConnectionModal({ open, onClose, editing, initialSection }: Props) {
  const { t } = useI18n()
  const startSection = (): ConnectionSection => editing?.driver ?? initialSection ?? 'postgresql'
  const [section, setSection] = useState<ConnectionSection>(startSection)
  const [wasOpen, setWasOpen] = useState(open)
  if (open !== wasOpen) {
    setWasOpen(open)
    if (open) setSection(startSection())
  }
  const editingApi = editing?.driver === 'http'
  const showDb = !editing || !editingApi
  const showApi = !editing || editingApi
  const label = section === 'import' ? t('api.importCollection') : section === 'http' ? t('api.coll.item') : DRIVER_LABELS[section]
  const title = editing ? (editingApi ? t('api.coll.titleEdit') : t('conn.titleEdit')) : t('conn.titleNew')

  const item = (key: ConnectionSection, icon: ReactNode, text: string) => (
    <SidebarMenuItem key={key}>
      <SidebarMenuButton size="sm" isActive={section === key} onClick={() => setSection(key)} className="gap-2 text-xs">
        {icon}
        <span>{text}</span>
      </SidebarMenuButton>
    </SidebarMenuItem>
  )

  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="flex h-[min(640px,90vh)] flex-col gap-0 overflow-hidden border-border-subtle bg-card p-0 sm:max-w-[820px]">
        <DialogDescription className="sr-only">{t('conn.dialogHint')}</DialogDescription>
        <SidebarProvider className="h-full min-h-0 items-stretch" style={{ '--sidebar-width': '13rem' } as CSSProperties}>
          <Sidebar collapsible="none" className="border-r border-border-subtle">
            <SidebarContent>
              {showDb && (
                <SidebarGroup>
                  <SidebarGroupLabel>{t('conn.sectionDatabases')}</SidebarGroupLabel>
                  <SidebarGroupContent>
                    <SidebarMenu>
                      {DRIVERS.map((d) => item(d, <DriverIcon driver={d} className="h-3.5 w-3.5" />, DRIVER_LABELS[d]))}
                    </SidebarMenu>
                  </SidebarGroupContent>
                </SidebarGroup>
              )}
              {showApi && (
                <SidebarGroup>
                  <SidebarGroupLabel>{t('conn.sectionApi')}</SidebarGroupLabel>
                  <SidebarGroupContent>
                    <SidebarMenu>
                      {item('http', <DriverIcon driver="http" className="h-3.5 w-3.5" />, t('api.coll.item'))}
                      {!editing && item('import', <Upload className="h-3.5 w-3.5" />, t('api.importCollection'))}
                    </SidebarMenu>
                  </SidebarGroupContent>
                </SidebarGroup>
              )}
            </SidebarContent>
          </Sidebar>
          <main className="flex min-w-0 flex-1 flex-col overflow-hidden">
            <header className="flex h-12 shrink-0 items-center gap-1.5 border-b border-border-subtle pl-5 pr-12">
              <DialogTitle className="text-sm font-medium text-muted-foreground">{title}</DialogTitle>
              <ChevronRight className="h-3.5 w-3.5 text-text-muted" />
              <span className="truncate text-sm font-medium text-foreground">{label}</span>
            </header>
            {section === 'import' ? (
              <ImportPanel collectionId={null} onDone={onClose} />
            ) : section === 'http' ? (
              <ApiCollectionForm editing={editingApi ? editing : null} onClose={onClose} />
            ) : (
              <DbConnectionForm editing={editingApi ? undefined : editing ?? undefined} onClose={onClose} driver={section} onDriverChange={setSection} />
            )}
          </main>
        </SidebarProvider>
      </DialogContent>
    </Dialog>
  )
}

/** The fields a driver switch resets: its default port, and Snowflake's TLS and account host. */
function withDriver(f: CreateConnectionInput, d: DbDriver): CreateConnectionInput {
  const next: CreateConnectionInput = { ...f, driver: d }
  const port = DEFAULT_PORTS[d]
  if (port !== undefined) next.port = port
  // Snowflake always uses TLS and is reached by account, never localhost:
  // neither setting must stick when switching to or from it.
  if (d === 'snowflake') {
    next.ssl = true
    if (f.host === 'localhost') next.host = ''
  } else if (f.driver === 'snowflake') {
    next.ssl = false
    if (!f.host) next.host = 'localhost'
  }
  return next
}

function DbConnectionForm({ onClose, editing, driver, onDriverChange }: {
  onClose: () => void
  editing: Connection | undefined
  driver: DbDriver
  onDriverChange: (d: DbDriver) => void
}) {
  const qc = useQueryClient()
  const { t } = useI18n()

  const { user } = useAuthStore()
  // Owner (a new connection is the user's own), administrator or `manage_connections`: may share.
  const canShare = !editing || canManageConnection(user, editing)

  const [form, setForm] = useState<CreateConnectionInput>({
    name: editing?.name ?? '',
    driver: editing?.driver ?? driver,
    host: editing?.host ?? 'localhost',
    port: editing?.port ?? DEFAULT_PORTS[editing?.driver ?? driver] ?? 5432,
    database: editing?.database ?? '',
    username: editing?.username ?? '',
    password: '',
    filePath: editing?.filePath ?? '',
    ssl: editing?.ssl ?? false,
    options: editing?.options ?? {},
    color: editing?.color ?? null,
    icon: editing?.icon ?? null,
    environment: editing?.environment ?? '',
  })

  const [ssh, setSsh] = useState(() => initialSshForm(editing))
  const sshSupported = supportsSsh(form.driver, form.host)

  // The sidebar picks the driver; a pasted connection string may change it too.
  useEffect(() => {
    setForm((f) => (f.driver === driver ? f : withDriver(f, driver)))
  }, [driver])
  useEffect(() => {
    onDriverChange(form.driver)
  }, [form.driver, onDriverChange])

  const [shareGroupIds, setShareGroupIds] = useState<string[]>([])
  const [shareUserIds, setShareUserIds] = useState<string[]>([])

  // Fetch available groups + users for sharing
  const { data: groupsData } = useQuery({
    queryKey: ['sharing', 'groups'],
    queryFn: sharingApi.groups,
    enabled: canShare,
    staleTime: 60_000,
  })
  const availableGroups = groupsData?.groups ?? []

  const { data: usersData } = useQuery({
    queryKey: ['sharing', 'users'],
    queryFn: sharingApi.users,
    enabled: canShare,
    staleTime: 60_000,
  })
  const availableUsers = usersData?.users ?? []

  // Load existing group assignments when editing
  const { data: connSharesData } = useQuery({
    queryKey: ['connection-shares', editing?.id],
    queryFn: () => connectionsApi.getConnectionShares(editing!.id),
    enabled: !!editing?.id && canShare,
  })
  const [sharesSynced, setSharesSynced] = useState(false)
  if (connSharesData && !sharesSynced) {
    setShareGroupIds((connSharesData.groups ?? []).map((g) => g.id))
    setShareUserIds((connSharesData.users ?? []).map((u) => u.id))
    setSharesSynced(true)
  }

  const [connString, setConnString] = useState('')
  const [parseError, setParseError] = useState('')
  const [testResult, setTestResult] = useState<{ ok: boolean; msg: string } | null>(null)
  const [testing, setTesting] = useState(false)
  const [copied, setCopied] = useState(false)

  const buildConnectionString = (): string => {
    if (form.driver === 'sqlite') return `sqlite://${form.filePath ?? ''}`
    if (form.driver === 'mongodb') {
      const user = encodeURIComponent(form.username ?? '')
      const auth = user ? `${user}:${form.password ? encodeURIComponent(form.password) : '<password>'}@` : ''
      const db = form.database ? `/${encodeURIComponent(form.database)}` : '/'
      const host = form.host ?? ''
      if (isMongoUri(host)) {
        // Credentials go back between the scheme and the hosts; the path is the database.
        const m = host.match(/^(mongodb(?:\+srv)?:\/\/)([^/?#]*)[^?#]*(\?.*)?$/i)
        return m ? `${m[1]}${auth}${m[2]}${db}${m[3] ?? ''}` : host
      }
      return `mongodb://${auth}${host}:${form.port ?? 27017}${db}${form.ssl ? '?tls=true' : ''}`
    }
    if (form.driver === 'redis') {
      if (isRedisUrl(form.host)) return form.host!.trim()
      const user = encodeURIComponent(form.username ?? '')
      const auth = form.password || user ? `${user}:${form.password ? encodeURIComponent(form.password) : '<password>'}@` : ''
      return `${form.ssl ? 'rediss' : 'redis'}://${auth}${form.host ?? ''}:${form.port ?? 6379}/${form.database || '0'}`
    }
    if (form.driver === 'snowflake') {
      const params = new URLSearchParams(Object.entries(form.options ?? {}).filter(([, v]) => v))
      const qs = params.toString()
      const pwd = form.password ? encodeURIComponent(form.password) : '<password>'
      return `snowflake://${encodeURIComponent(form.username ?? '')}:${pwd}@${form.host ?? ''}/${form.database ?? ''}${qs ? `?${qs}` : ''}`
    }
    const isTrinoDriver = form.driver === 'trino'
    const scheme = form.driver === 'mysql' ? 'mysql'
      : form.driver === 'oracle' ? 'oracle'
      : form.driver === 'mssql' ? 'sqlserver'
      : isTrinoDriver ? 'trino' : 'postgresql'
    const user = encodeURIComponent(form.username ?? '')
    const pwd = form.password ? encodeURIComponent(form.password) : '<password>'
    // Trino authentication is optional: without a password the user is sent alone.
    const auth = user ? (isTrinoDriver && !form.password ? `${user}@` : `${user}:${pwd}@`) : ''
    const host = form.host ?? ''
    const port = form.port != null ? `:${form.port}` : ''
    const db = form.database ? `/${form.database}` : ''
    // Trino has no `sslmode` parameter (TLS just means an https coordinator), and
    // no `trinos://` scheme exists in any Trino client — so TLS travels as `ssl=true`,
    // which parseConnectionString understands for every driver.
    const ssl = form.ssl ? (isTrinoDriver ? '?ssl=true' : '?sslmode=require') : ''
    return `${scheme}://${auth}${host}${port}${db}${ssl}`
  }

  const handleCopyString = async () => {
    try {
      await copyText(buildConnectionString())
      setCopied(true)
      setTimeout(() => setCopied(false), 1500)
    } catch {
      // noop
    }
  }

  const set = <K extends keyof CreateConnectionInput>(k: K, v: CreateConnectionInput[K]) =>
    setForm((f) => ({ ...f, [k]: v }))

  const handlePasteConnString = (value: string) => {
    setConnString(value)
    setParseError('')

    if (!value.trim()) return

    const parsed = parseConnectionString(value)
    if (!parsed) {
      setParseError(t('conn.parseError'))
      return
    }

    // Fill form fields from parsed string
    setForm((f) => {
      const merged = { ...f, ...parsed }
      return {
        ...merged,
        // A MongoDB URI host is named after its (first) cluster host, not the whole URI.
        name: f.name || `${(parsed.host ?? 'localhost').replace(/^mongodb(\+srv)?:\/\//i, '').split(/[/?,]/)[0]}/${parsed.database ?? ''}`,
      }
    })
  }

  const mutation = useMutation({
    mutationFn: async () => {
      const payload: CreateConnectionInput = {
        name: form.name,
        driver: form.driver,
        ssl: form.ssl,
        ...(form.host ? { host: form.host } : {}),
        // Snowflake is reached by account: the port left by another driver is not sent.
        ...(form.port != null && form.driver !== 'snowflake' ? { port: form.port } : {}),
        ...(form.database ? { database: form.database } : {}),
        ...(form.username ? { username: form.username } : {}),
        ...(form.password ? { password: form.password } : {}),
        ...(form.filePath ? { filePath: form.filePath } : {}),
        // Snowflake warehouse/role; cleared (null) when an edited connection leaves Snowflake.
        ...(form.driver === 'snowflake'
          ? { options: filledOptions(form.options) }
          : editing?.options ? { options: null } : {}),
        // Editing sends them even empty: null clears them.
        ...(editing || form.color ? { color: form.color ?? null } : {}),
        ...(editing || form.icon ? { icon: form.icon ?? null } : {}),
        ...(form.environment ? { environment: form.environment } : {}),
        ...sshPayload(ssh, sshSupported, editing),
      }
      const result = editing
        ? await connectionsApi.update(editing.id, payload)
        : await connectionsApi.create(payload)
      // Save share assignments if admin — once the current ones are known: saving
      // before they loaded used to send empty lists and remove every share.
      if (canShare && (!editing || sharesSynced)) {
        const connId = editing?.id ?? result.connection.id
        await connectionsApi.setConnectionShares(connId, shareGroupIds, shareUserIds)
      }
      return result
    },
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['connections'] })
      qc.invalidateQueries({ queryKey: ['connection-shares'] })
      onClose()
    },
  })

  const handleTest = async () => {
    setTesting(true)
    setTestResult(null)
    try {
      const r = editing
        ? await connectionsApi.test(editing.id)
        : form.driver === 'sqlite'
        ? await connectionsApi.testRaw({ driver: 'sqlite', ...(form.filePath ? { filePath: form.filePath } : {}), ssl: false })
        : await connectionsApi.testRaw({
            driver: form.driver,
            ...(form.host ? { host: form.host } : {}),
            ...(form.port != null && form.driver !== 'snowflake' ? { port: form.port } : {}),
            ...(form.database ? { database: form.database } : {}),
            ...(form.username ? { username: form.username } : {}),
            ...(form.password ? { password: form.password } : {}),
            ...(form.driver === 'snowflake' ? { options: filledOptions(form.options) } : {}),
            ssl: form.ssl,
            ...sshPayload(ssh, sshSupported),
          })
      setTestResult({ ok: r.ok, msg: r.ok ? `OK — ${r.latencyMs}ms` : (r.error ?? t('conn.testFail')) })
    } catch (err) {
      const msg = err instanceof Error ? err.message : t('conn.testFail')
      setTestResult({ ok: false, msg })
    } finally {
      setTesting(false)
    }
  }

  return (
        <form
          onSubmit={(e) => {
            e.preventDefault()
            mutation.mutate()
          }}
          className="flex min-h-0 flex-1 flex-col"
        >
          <div className="flex-1 space-y-4 overflow-y-auto p-5">
          {/* ── Mode toggle (create only) ────────── */}
          {!editing && (
            <Tabs defaultValue="string">
              <TabsList className="w-full">
                <TabsTrigger value="string" className="flex-1 gap-1.5">
                  <Link2 className="h-3 w-3" />
                  {t('conn.tabString')}
                </TabsTrigger>
                <TabsTrigger value="manual" className="flex-1 gap-1.5">
                  <FormInput className="h-3 w-3" />
                  {t('conn.tabManual')}
                </TabsTrigger>
              </TabsList>

              <TabsContent value="string">
                <div className="space-y-2">
                  <Label>{t('conn.pasteString')}</Label>
                  <Input
                    value={connString}
                    onChange={(e) => handlePasteConnString(e.target.value)}
                    placeholder="postgresql://user:password@host:5432/mydb"
                    className="font-mono text-xs"
                    autoFocus
                  />
                  {parseError && (
                    <p className="text-xs text-destructive">{parseError}</p>
                  )}
                  {connString && !parseError && form.host !== 'localhost' && (
                    <div className="rounded-md border border-primary/20 bg-dblumi-subtle p-2.5 text-xs text-muted-foreground grid grid-cols-[auto_1fr] gap-x-3 gap-y-0.5">
                      <span className="text-text-muted">{t('conn.parsedDriver')}</span><span>{form.driver}</span>
                      <span className="text-text-muted">{t('conn.parsedHost')}</span><span className="break-all">{isMongoUri(form.host) || form.driver === 'snowflake' || form.port == null ? form.host : `${form.host}:${form.port}`}</span>
                      <span className="text-text-muted">{t('conn.parsedDb')}</span><span>{form.database}</span>
                      <span className="text-text-muted">{t('conn.parsedUser')}</span><span>{form.username}</span>
                      <span className="text-text-muted">{t('conn.parsedSsl')}</span><span>{form.ssl ? t('conn.parsedSslYes') : t('conn.parsedSslNo')}</span>
                    </div>
                  )}
                </div>
              </TabsContent>

              <TabsContent value="manual">
                <ManualFields form={form} set={set} editing={false} t={t} />
              </TabsContent>
            </Tabs>
          )}

          {/* When editing, always show manual fields */}
          {editing && <ManualFields form={form} set={set} editing={true} t={t} />}

          {/* Name (always visible) */}
          <div className="space-y-1.5">
            <Label>{t('conn.name')}</Label>
            <div className="flex items-center gap-2">
              <IconPicker
                value={form.icon}
                onChange={(icon) => set('icon', icon)}
                color={form.color}
                onColorChange={(c) => set('color', c)}
                trigger={
                  <Tip label={t('conn.look')}><Button type="button" variant="outline" size="icon" className="h-9 w-9 flex-shrink-0" aria-label={t('conn.look')}>
                    <ConnectionGlyph conn={{ driver: form.driver, environment: form.environment || null, icon: form.icon ?? null, color: form.color ?? null }} />
                  </Button></Tip>
                }
              />
              <Input
                value={form.name}
                onChange={(e) => set('name', e.target.value)}
                required
                placeholder={t('conn.namePlaceholder')}
              />
            </div>
          </div>

          {/* Environment */}
          <div className="space-y-1.5">
            <Label>
              {t('conn.environment')}{' '}
              <span className="text-text-muted font-normal">{t('conn.environmentOptional')}</span>
            </Label>
            <div className="flex items-center gap-2">
              <div className="flex gap-1.5">
                {ENVIRONMENTS.map((e) => (
                  <button
                    key={e}
                    type="button"
                    onClick={() => set('environment', form.environment === e ? '' : e)}
                    className={cn(
                      'px-2 py-0.5 rounded text-[11px] font-semibold uppercase tracking-wide border transition-all',
                      form.environment === e
                        ? envBadgeStyle(e)
                        : 'bg-transparent text-text-muted border-border hover:border-border-strong hover:text-muted-foreground',
                    )}
                  >
                    {e}
                  </button>
                ))}
              </div>
              <Input
                value={
                  ENVIRONMENTS.includes(form.environment as typeof ENVIRONMENTS[number])
                    ? ''
                    : (form.environment ?? '')
                }
                onChange={(e) => set('environment', e.target.value)}
                placeholder="custom…"
                className="h-7 text-xs flex-1"
                maxLength={12}
              />
            </div>
          </div>

          {/* Visibility */}
          {canShare && (
            <div className="space-y-1.5">
              <Label className="text-xs">{t('admin.connGroups')}</Label>
              <ComboboxChips
                options={[
                  ...availableGroups.map((g) => ({ id: `g:${g.id}`, label: `${g.name}`, color: g.color ?? undefined })),
                  ...availableUsers.map((u) => ({ id: `u:${u.id}`, label: `${u.name} (${u.email})`, minQuery: 3 })),
                ]}
                selected={[...shareGroupIds.map((id) => `g:${id}`), ...shareUserIds.map((id) => `u:${id}`)]}
                onChange={(ids) => {
                  setShareGroupIds(ids.filter((id) => id.startsWith('g:')).map((id) => id.slice(2)))
                  setShareUserIds(ids.filter((id) => id.startsWith('u:')).map((id) => id.slice(2)))
                }}
                placeholder={t('admin.addMembers')}
              />
              <p className="text-[11px] text-text-muted">{t('conn.shareHint')}</p>
            </div>
          )}

          {/* SSL */}
          {form.driver !== 'sqlite' && (
            <div className="flex items-center gap-2">
              <Switch
                id="ssl-toggle"
                checked={form.ssl}
                onCheckedChange={(checked) => set('ssl', checked)}
              />
              <Label htmlFor="ssl-toggle" className="text-sm text-muted-foreground cursor-pointer">
                SSL
              </Label>
            </div>
          )}

          {/* SSH tunnel */}
          {sshSupported && <SshSection value={ssh} onChange={setSsh} editing={editing} t={t} />}

          {/* Test result */}
          {testResult && (
            <div
              className={cn(
                'flex items-center gap-2 rounded-md border px-3 py-2 text-xs',
                testResult.ok
                  ? 'border-success/30 bg-success/10 text-success'
                  : 'border-destructive/30 bg-destructive/10 text-destructive',
              )}
            >
              {testResult.ok ? <CheckCircle className="h-3.5 w-3.5" /> : <XCircle className="h-3.5 w-3.5" />}
              {testResult.msg}
            </div>
          )}

          {mutation.error && (
            <p className="text-xs text-destructive">{(mutation.error as Error).message}</p>
          )}
          </div>

          <div className="flex items-center justify-between gap-2 border-t border-border-subtle px-5 py-3">
            <div className="flex gap-1">
              <Button type="button" variant="ghost" size="sm" onClick={handleTest} disabled={testing || (form.driver === 'sqlite' ? !form.filePath : !form.host)}>
                {testing && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                {t('conn.test')}
              </Button>
              {editing && (
                <Button type="button" variant="ghost" size="sm" onClick={handleCopyString}>
                  {copied ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
                  {copied ? t('conn.copied') : t('conn.copyString')}
                </Button>
              )}
            </div>
            <div className="flex gap-2">
              <Button type="button" variant="ghost" size="sm" onClick={onClose}>
                {t('conn.cancel')}
              </Button>
              <Button type="submit" size="sm" disabled={mutation.isPending}>
                {mutation.isPending && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                {editing ? t('conn.save') : t('conn.create')}
              </Button>
            </div>
          </div>
        </form>
  )
}

// ── Manual form fields (extracted for reuse) ────
function ManualFields({
  form,
  set,
  editing,
  t,
}: {
  form: CreateConnectionInput
  set: <K extends keyof CreateConnectionInput>(k: K, v: CreateConnectionInput[K]) => void
  editing: boolean
  t: (key: TranslationKey, replacements?: Record<string, string | number>) => string
}) {
  const isSQLite = form.driver === 'sqlite'
  const isTrino = form.driver === 'trino'
  const isMongo = form.driver === 'mongodb'
  const isRedis = form.driver === 'redis'
  const isSnowflake = form.driver === 'snowflake'
  // A mongodb+srv:// or multi-host URI, or a redis:// URL, carries its own hosts and
  // ports; Snowflake is reached by account identifier.
  const hostIsUri = (isMongo && isMongoUri(form.host)) || (isRedis && isRedisUrl(form.host))
  const portless = hostIsUri || isSnowflake
  // Servers that may run without authentication.
  const authOptional = isMongo || isRedis
  const setOption = (key: string, value: string) => set('options', { ...(form.options ?? {}), [key]: value })

  const hostPlaceholder = isMongo ? t('conn.hostOrUriPlaceholder')
    : isRedis ? t('conn.redisHostPlaceholder')
    : form.driver === 'mssql' ? t('conn.mssqlHostPlaceholder')
    : isSnowflake ? t('conn.accountPlaceholder')
    : undefined
  const databaseLabel = isTrino ? t('conn.catalog') : isRedis ? t('conn.redisDb') : t('conn.database')
  const databaseHint = isTrino ? t('conn.catalogHint')
    : isMongo ? t('conn.mongoDatabaseHint')
    : isRedis ? t('conn.redisDbHint')
    : isSnowflake ? t('conn.snowflakeDatabaseHint')
    : t('conn.databaseHint')
  const databasePlaceholder = isTrino ? t('conn.catalogPlaceholder')
    : isMongo ? t('conn.mongoDatabasePlaceholder')
    : isRedis ? '0'
    : isSnowflake ? t('conn.snowflakeDatabasePlaceholder')
    : t('conn.databasePlaceholder')

  return (
    <>
      {isSQLite ? (
        /* SQLite — file path only */
        <div className="space-y-1.5">
          <Label>{t('conn.filePath')}</Label>
          <Input
            value={form.filePath ?? ''}
            onChange={(e) => set('filePath', e.target.value)}
            placeholder={t('conn.filePathPlaceholder')}
            required
          />
        </div>
      ) : (
        <>
          {/* Host + Port — MongoDB and Redis also take a URI here, which carries its port;
              Snowflake takes an account identifier */}
          <div className="grid grid-cols-3 gap-3">
            <div className={cn('space-y-1.5', portless ? 'col-span-3' : 'col-span-2')}>
              <Label>{isSnowflake ? t('conn.account') : isMongo || isRedis ? t('conn.hostOrUri') : t('conn.host')}</Label>
              <Input
                value={form.host ?? ''}
                onChange={(e) => set('host', e.target.value)}
                placeholder={hostPlaceholder}
                className={cn(hostIsUri && 'font-mono text-xs')}
                required
              />
            </div>
            {!portless && (
              <div className="space-y-1.5">
                <Label>{t('conn.port')}</Label>
                <Input
                  type="number"
                  value={form.port ?? ''}
                  onChange={(e) => set('port', Number(e.target.value))}
                  required
                />
              </div>
            )}
          </div>

          {/* Database — "catalog[/schema]" for Trino, "database[/schema]" for Snowflake, an index for Redis */}
          <div className="space-y-1.5">
            <Label>
              {databaseLabel}{' '}
              <span className="text-text-muted font-normal text-xs">{databaseHint}</span>
            </Label>
            <Input
              value={form.database ?? ''}
              onChange={(e) => set('database', e.target.value)}
              placeholder={databasePlaceholder}
              inputMode={isRedis ? 'numeric' : undefined}
            />
          </div>

          {/* Snowflake warehouse + role (stored as non-secret options) */}
          {isSnowflake && (
            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <Label>
                  {t('conn.warehouse')}{' '}
                  <span className="text-text-muted font-normal text-xs">{t('conn.environmentOptional')}</span>
                </Label>
                <Input value={form.options?.['warehouse'] ?? ''} onChange={(e) => setOption('warehouse', e.target.value)} placeholder="COMPUTE_WH" />
              </div>
              <div className="space-y-1.5">
                <Label>
                  {t('conn.role')}{' '}
                  <span className="text-text-muted font-normal text-xs">{t('conn.environmentOptional')}</span>
                </Label>
                <Input value={form.options?.['role'] ?? ''} onChange={(e) => setOption('role', e.target.value)} placeholder="ANALYST" />
              </div>
            </div>
          )}

          {/* Username + Password */}
          <div className="grid grid-cols-2 gap-3">
            <div className="space-y-1.5">
              <Label>
                {t('conn.username')}{' '}
                {/* MongoDB and Redis servers may run without authentication */}
                {authOptional && <span className="text-text-muted font-normal text-xs">{t('conn.environmentOptional')}</span>}
              </Label>
              <Input value={form.username ?? ''} onChange={(e) => set('username', e.target.value)} required={!authOptional} />
            </div>
            <div className="space-y-1.5">
              <Label>
                {isSnowflake ? t('conn.passwordOrKey') : t('conn.password')}{' '}
                {/* Trino, MongoDB and Redis may run without an authenticator: an empty password is valid */}
                {(isTrino || authOptional) && <span className="text-text-muted font-normal text-xs">{t('conn.environmentOptional')}</span>}
              </Label>
              <Input
                type="password"
                value={form.password ?? ''}
                onChange={(e) => set('password', e.target.value)}
                placeholder={editing ? t('conn.passwordUnchanged') : isSnowflake ? t('conn.passwordOrKeyPlaceholder') : ''}
              />
            </div>
          </div>
        </>
      )}
    </>
  )
}
