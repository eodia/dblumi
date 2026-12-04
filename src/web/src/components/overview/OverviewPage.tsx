// src/web/src/components/overview/OverviewPage.tsx
import { useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { connectionsApi, type DbDriver } from '@/api/connections'
import { useEditorStore } from '@/stores/editor.store'
import { useI18n } from '@/i18n'
import { StatsCards } from './StatsCards'
import { ActivityCard } from './ActivityCard'
import { QuickAccessCard } from './QuickAccessCard'
import { ErdDiagram } from './ErdDiagram'
import { Supervision } from './Supervision'
import { Server, RefreshCw, Users, Database, ChevronRight, LayoutDashboard, Activity } from 'lucide-react'
import { cn } from '@/lib/utils'
import { driverCaps, DRIVER_LABELS } from '@/lib/drivers'
import { canManageConnection } from '@/lib/permissions'
import { useAuthStore } from '@/stores/auth.store'
import { hasDatabaseLevel } from '@/components/explorer/deep-index'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Tooltip, TooltipContent, TooltipTrigger, TooltipProvider } from '@/components/ui/tooltip'
import { DriverIcon, envBadgeClass } from '@/components/ui/driver-icon'
import { dbUsersApi } from '@/api/db-users'
import { DbUsersModal } from './DbUsersModal'

type Props = { onNavigate: (page: 'sql-editor' | 'tables') => void }

function ConnectionStatusBar({ connectionId, driver }: { connectionId: string; driver?: string | undefined }) {
  const { t } = useI18n()
  // No database user catalog served by the API (501): Trino delegates authentication
  // to its coordinator, SQLite has no users, the others manage theirs in the editor.
  const supportsDbUsers = driverCaps(driver as DbDriver | undefined).dbUsers
  const [checking, setChecking] = useState(false)
  const [latency, setLatency] = useState<number | null>(null)
  const [usersOpen, setUsersOpen] = useState(false)

  const activeDatabase = useEditorStore((s) => s.activeDatabase)
  const { data: stats } = useQuery({
    queryKey: ['dbstats', connectionId, activeDatabase ?? ''],
    queryFn: () => connectionsApi.stats(connectionId, activeDatabase),
    staleTime: 5 * 60_000,
    retry: 1,
  })

  const { data: usersData } = useQuery({
    queryKey: ['db-users', connectionId],
    queryFn: () => dbUsersApi.list(connectionId),
    staleTime: 60_000,
    retry: false,
    enabled: false,  // only populated when modal opens; we just read the cached count
  })

  const handleCheck = async () => {
    setChecking(true)
    try {
      const r = await connectionsApi.test(connectionId)
      if (r.ok && r.latencyMs != null) setLatency(r.latencyMs)
    } catch {
      setLatency(null)
    } finally {
      setChecking(false)
    }
  }

  return (
    <>
      <div className="flex items-center justify-between px-1">
        <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
          <Server className="h-3 w-3" />
          <span>{stats?.version ?? '—'}</span>
        </div>
        <div className="flex gap-2">
          {supportsDbUsers && (
            <TooltipProvider delayDuration={300}>
              <Tooltip>
                <TooltipTrigger asChild>
                  <button
                    type="button"
                    onClick={() => setUsersOpen(true)}
                    className="flex items-center gap-1.5 h-6 px-2.5 rounded-full text-xs font-medium transition-colors bg-surface-raised text-muted-foreground hover:text-foreground hover:bg-surface-overlay border border-border"
                  >
                    <Users className="h-3 w-3" />
                    <span>{t('overview.dbUsers')}</span>
                    {usersData?.count != null && (
                      <span className="bg-indigo-500/20 text-indigo-400 rounded-full px-1.5 py-px text-[10px] font-semibold">
                        {usersData.count}
                      </span>
                    )}
                  </button>
                </TooltipTrigger>
                <TooltipContent>{t('overview.dbUsersTooltip')}</TooltipContent>
              </Tooltip>
            </TooltipProvider>
          )}
          <TooltipProvider delayDuration={300}>
            <Tooltip>
              <TooltipTrigger asChild>
                <button
                  type="button"
                  onClick={handleCheck}
                  disabled={checking}
                  className={cn(
                    'flex items-center gap-1.5 h-6 px-2.5 rounded-full text-xs font-medium transition-colors disabled:opacity-60',
                    latency != null
                      ? 'bg-emerald-500/15 text-emerald-400 border border-emerald-500/30 hover:bg-emerald-500/25'
                      : 'bg-surface-raised text-muted-foreground hover:text-foreground hover:bg-surface-overlay border border-border',
                  )}
                >
                  <RefreshCw className={cn('h-3 w-3', checking && 'animate-spin')} />
                  <span className="tabular-nums">
                    {latency != null ? `${latency} ms` : t('overview.latency')}
                  </span>
                </button>
              </TooltipTrigger>
              <TooltipContent>{t('overview.latencyTooltip')}</TooltipContent>
            </Tooltip>
          </TooltipProvider>
        </div>
      </div>
      {supportsDbUsers && (
        <DbUsersModal
          connectionId={connectionId}
          open={usersOpen}
          onOpenChange={setUsersOpen}
        />
      )}
    </>
  )
}

export function OverviewPage({ onNavigate }: Props) {
  const { t } = useI18n()
  const activeConnectionId = useEditorStore((s) => s.activeConnectionId)
  const activeDatabase = useEditorStore((s) => s.activeDatabase)
  const user = useAuthStore((s) => s.user)
  const [tab, setTab] = useState<'overview' | 'supervision'>('overview')

  const { data: connList } = useQuery({
    queryKey: ['connections'],
    queryFn: connectionsApi.list,
    staleTime: 5 * 60_000,
  })
  const activeConn = connList?.connections.find((c) => c.id === activeConnectionId)

  if (!activeConnectionId) {
    return (
      <div className="flex-1 flex flex-col items-center justify-center gap-2 text-text-muted bg-background text-center h-full">
        <Database className="h-8 w-8 opacity-20" />
        <span className="text-xs">{t('overview.noConnection')}</span>
        <span className="text-[11px] text-text-muted/60">{t('overview.noConnectionHint')}</span>
      </div>
    )
  }

  const database = activeDatabase ?? activeConn?.database ?? null
  const host = activeConn?.driver === 'sqlite' ? activeConn.filePath : activeConn?.host

  return (
    <div className="h-full overflow-auto p-6 space-y-4">
      {/* Title: connection › database */}
      <div className="flex items-center gap-3 px-1">
        {activeConn && (
          <DriverIcon driver={activeConn.driver} environment={activeConn.environment} />
        )}
        <div className="flex items-center gap-2 min-w-0">
          <h1 className="text-lg font-semibold truncate">{activeConn?.name ?? '—'}</h1>
          {database && (<>
            <ChevronRight className="h-4 w-4 flex-shrink-0 text-muted-foreground" />
            <span className="flex min-w-0 items-center gap-1.5 text-lg font-mono">
              <Database className="h-4 w-4 flex-shrink-0 text-primary/80" />
              <span className="truncate">{database}</span>
            </span>
          </>)}
          {activeConn?.environment && (
            <span className={cn('px-1.5 py-px rounded text-[10px] font-bold uppercase tracking-widest border leading-none flex-shrink-0', envBadgeClass(activeConn.environment))}>
              {activeConn.environment}
            </span>
          )}
        </div>
        {host && (
          <span className="text-xs text-muted-foreground ml-auto flex-shrink-0 truncate">{host}</span>
        )}
      </div>

      <Tabs value={tab} onValueChange={(v) => setTab(v as 'overview' | 'supervision')}>
        <TabsList className="h-8">
          <TabsTrigger value="overview" className="gap-1.5 px-3 py-1 text-xs">
            <LayoutDashboard className="h-3.5 w-3.5" />
            {t('overview.tabOverview')}
          </TabsTrigger>
          <TabsTrigger value="supervision" className="gap-1.5 px-3 py-1 text-xs">
            <Activity className="h-3.5 w-3.5" />
            {t('overview.tabSupervision')}
          </TabsTrigger>
        </TabsList>
        <TabsContent value="overview" className="mt-4 space-y-4">
          <ConnectionStatusBar connectionId={activeConnectionId} driver={activeConn?.driver} />
          <StatsCards connectionId={activeConnectionId} />
          <div className="grid grid-cols-2 gap-3">
            <QuickAccessCard connectionId={activeConnectionId} environment={activeConn?.environment ?? null} onNavigate={onNavigate} />
            <ActivityCard connectionId={activeConnectionId} environment={activeConn?.environment ?? null} onNavigate={onNavigate} />
          </div>
          <ErdDiagram connectionId={activeConnectionId} onNavigate={onNavigate} />
        </TabsContent>
        <TabsContent value="supervision" className="mt-4">
          {/* Mounted only while shown: its auto-refresh stops with the tab. */}
          {tab === 'supervision' && (
            <Supervision
              key={`${activeConnectionId}:${database ?? ''}`}
              connectionId={activeConnectionId}
              database={activeDatabase}
              driverLabel={activeConn ? DRIVER_LABELS[activeConn.driver] : ''}
              withDatabases={activeConn ? hasDatabaseLevel(activeConn) : false}
              canManage={!!activeConn && canManageConnection(user, activeConn)}
              onNavigate={onNavigate}
            />
          )}
        </TabsContent>
      </Tabs>
    </div>
  )
}
