import { useState, useEffect, useRef, useCallback } from 'react'
import { useThemeStore } from '@/stores/theme.store'
import { ChangePasswordDialog } from '@/components/auth/ChangePasswordDialog'
import { IntegrationsPage } from '@/components/integrations/IntegrationsPage'
import { selectIntegrations } from '@/components/integrations/integrations.store'
import { toast } from 'sonner'
import { useQuery, useMutation, useQueryClient } from '@tanstack/react-query'
import {
  DndContext,
  PointerSensor,
  useSensor,
  useSensors,
  closestCenter,
  type DragEndEvent,
} from '@dnd-kit/core'
import {
  SortableContext,
  horizontalListSortingStrategy,
  useSortable,
} from '@dnd-kit/sortable'
import { CSS } from '@dnd-kit/utilities'
import {
  Table2,
  TerminalSquare,
  LogOut,
  ChevronsUpDown,
  Plus,
  Check,
  ChevronDown,
  FileCode2,
  X,
  Play,
  Loader2,
  Save,
  MoreHorizontal,
  Sparkles,
  Languages,
  Braces,
  Settings2,
  KeyRound,
  Webhook,
  Sun,
  Moon,
  Monitor,
  History,
  CalendarClock,
} from 'lucide-react'
import {
  SidebarProvider,
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupContent,
  SidebarMenu,
  SidebarMenuItem,
  SidebarMenuButton,
  SidebarInset,
  SidebarTrigger,
  SidebarRail,
  useSidebar,
} from '@/components/ui/sidebar'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
  DropdownMenuSub,
  DropdownMenuSubTrigger,
  DropdownMenuSubContent,
} from '@/components/ui/dropdown-menu'
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuShortcut,
  ContextMenuTrigger,
} from '@/components/ui/context-menu'
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogFooter,
} from '@/components/ui/dialog'
import { Separator } from '@/components/ui/separator'
import { Input } from '@/components/ui/input'
import { Button } from '@/components/ui/button'
import logoDark from '@/assets/logo-dblumi.svg'
import logoLight from '@/assets/logo-dblumi-light.svg'
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
  TooltipProvider, Tip } from '@/components/ui/tooltip'
import {
  ResizablePanelGroup,
  ResizablePanel,
  ResizableHandle,
} from '@/components/ui/resizable'
import { connectionsApi, type Connection } from '@/api/connections'
import { savedQueriesApi } from '@/api/saved-queries'
import { useAuthStore } from '@/stores/auth.store'
import { adminAccessOf, can } from '@/lib/permissions'
import type { User } from '@/api/auth'
import { useEditorStore, type DbTarget } from '@/stores/editor.store'
import { DbExplorer } from '@/components/explorer/DbExplorer'
import { SchemaSidebar } from '@/components/schema/SchemaSidebar'
import { SqlEditor } from '@/components/editor/SqlEditor'
import { ResultsTable } from '@/components/results/ResultsTable'
import { ExplainButton } from '@/components/results/ExplainButton'
import { ExplainQueryButton } from '@/components/copilot/ExplainQueryButton'
import { GuardrailModal } from '@/components/results/GuardrailModal'
import { QueryBuilderHost } from '@/components/query-builder/QueryBuilderDialog'
import { QueryBuilderButton } from '@/components/query-builder/QueryBuilderButton'
import { ConnectionModal } from '@/components/connections/ConnectionModal'
import { ApiRequestEditor } from '@/components/api/ApiRequestEditor'
import { ApiDialogsHost } from '@/components/api/ApiDialogsHost'
import { saveApiTab } from '@/components/api/api.store'
import { MethodBadge } from '@/components/api/common'
import { SaveQueryModal } from '@/components/saved-queries/SaveQueryModal'
import { CommandPalette } from '@/components/command-palette/CommandPalette'
import { QueryHistoryPanel } from '@/components/history/QueryHistoryPanel'
import { setHistoryOpen } from '@/stores/history.store'
import { CopilotPanel } from '@/components/copilot/CopilotPanel'
import { CopilotStar } from '@/components/copilot/CopilotStar'
import { useCopilotInfo } from '@/api/settings'
import { setCopilotOpen, useCopilotStore } from '@/stores/copilot.store'

const COPILOT_SHORTCUT = typeof navigator !== 'undefined' && /Mac|iPhone|iPad/.test(navigator.platform) ? '⌘J' : 'Ctrl J'
import { CollabChat } from '@/components/editor/CollabChat'
import { AdminPage } from '@/components/admin/AdminPage'
import { OverviewPage } from '@/components/overview/OverviewPage'
import { SlideToConfirm } from '@/components/ui/slide-to-confirm'
import { lookHex } from '@/components/ui/look'
import { ImportDialog } from '@/components/import/ImportDialog'
import { SyncDialog, type SyncPreset } from '@/components/sync/SyncDialog'
import { CompareDialog } from '@/components/compare/CompareDialog'
import { ScheduledTasksDialog } from '@/components/tasks/ScheduledTasksDialog'
import { openTasks } from '@/components/tasks/tasks.store'
import { AiGenerateDialog } from '@/components/ai-generate/AiGenerateDialog'
import { cn } from '@/lib/utils'
import { useI18n, type TranslationKey } from '@/i18n'
import { useDynamicHead } from '@/hooks/use-dynamic-head'

/** Under the e-mail of the user menu: « Administrateur », or the user's own groups. */
function userGroupsLabel(user: User | null, t: (key: TranslationKey) => string) {
  if (!user) return ''
  if (user.isAdmin) return t('user.admin')
  const groups = (user.groups ?? []).filter((g) => g.kind === 'custom').map((g) => g.name)
  return groups.length ? groups.join(', ') : t('user.member')
}

type NavPage = 'overview' | 'tables' | 'sql-editor' | 'admin' | 'integrations'

// ── Sortable single tab ───────────────────────────────────────────────────
function SortableTab({
  tab,
  isActive,
  isProd,
  onActivate,
  onClose,
  onCloseOthers,
  onCloseToLeft,
  onCloseToRight,
  onCloseAll,
}: {
  tab: import('@/stores/editor.store').QueryTab
  isActive: boolean
  isProd?: boolean
  onActivate: () => void
  onClose: () => void
  onCloseOthers: () => void
  onCloseToLeft: () => void
  onCloseToRight: () => void
  onCloseAll: () => void
}) {
  const { t } = useI18n()
  const { attributes, listeners, setNodeRef, transform, transition, isDragging } = useSortable({ id: tab.id })
  const connCache = useQueryClient().getQueryData<{ connections: Connection[] }>(['connections'])
  const tabConn = tab.connectionId ? connCache?.connections.find((c) => c.id === tab.connectionId) : undefined
  const connColor = lookHex(tabConn?.color)
  const tabDatabase = tab.database ?? tabConn?.database ?? null
  const tooltip = [tab.name, tabConn && `${tabConn.name}${tabDatabase ? ` › ${tabDatabase}` : ''}`].filter(Boolean).join('\n')

  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <Tip label={tooltip}><div
          ref={setNodeRef}
          style={{ transform: CSS.Transform.toString(transform), transition, zIndex: isDragging ? 10 : undefined }}
          className={cn(
            'group flex items-center gap-1.5 px-3 h-full text-xs border-r border-border-subtle select-none flex-shrink-0 transition-colors',
            isActive
              ? cn('bg-background text-foreground border-b-2 -mb-px', isProd ? 'border-b-destructive' : 'border-b-primary')
              : 'text-muted-foreground hover:text-foreground hover:bg-surface-raised',
            isDragging && 'opacity-50',
          )}
          // Middle click closes. Preventing its mousedown stops the browser's
          // autoscroll on the scrollable tab bar, which otherwise eats the auxclick.
          onMouseDown={(e) => { if (e.button === 1) e.preventDefault() }}
          onAuxClick={(e) => { if (e.button === 1) { e.preventDefault(); e.stopPropagation(); onClose() } }}
        >
          <div
            {...attributes}
            {...listeners}
            onClick={onActivate}
            className="flex items-center gap-1.5 cursor-pointer"
          >
            {tab.kind === 'api' ? <MethodBadge method={tab.api?.spec.method ?? 'GET'} className="w-auto text-[8px]" />
              : tab.kind === 'table' ? <Table2 className="h-3 w-3 flex-shrink-0 opacity-70" style={connColor ? { color: connColor } : undefined} />
              : tab.kind === 'function' ? <Braces className="h-3 w-3 flex-shrink-0 opacity-70" style={connColor ? { color: connColor } : undefined} />
              : <TerminalSquare className="h-3 w-3 flex-shrink-0 opacity-70" style={connColor ? { color: connColor } : undefined} />
            }
            <span className={cn('truncate max-w-[120px]', tab.kind === 'table' && 'font-mono')}>
              {tab.kind === 'api'
                ? tab.api?.dirty && <span className="text-muted-foreground mr-0.5">*</span>
                : tab.kind !== 'table' && tab.originalSql !== undefined && tab.sql !== tab.originalSql && <span className="text-muted-foreground mr-0.5">*</span>}{tab.name}
            </span>
            {tab.database && tab.database !== tabConn?.database && (
              <span className="max-w-[80px] truncate rounded bg-surface-overlay px-1 font-mono text-[9px] text-text-muted">{tab.database}</span>
            )}
            {tab.unreadChat > 0 && (
              <span className="w-1.5 h-1.5 rounded-full bg-destructive flex-shrink-0" />
            )}
          </div>

          <button
            onClick={(e) => { e.stopPropagation(); onClose() }}
            className="opacity-0 group-hover:opacity-100 rounded p-px hover:bg-surface-overlay text-text-muted hover:text-foreground transition-all"
          >
            <X className="h-3 w-3" />
          </button>
        </div></Tip>
      </ContextMenuTrigger>

      <ContextMenuContent className="w-52">
        <ContextMenuItem onClick={onClose}>
          {t('tab.close')} <ContextMenuShortcut>Alt+W</ContextMenuShortcut>
        </ContextMenuItem>
        <ContextMenuItem onClick={onCloseOthers}>{t('tab.closeOthers')}</ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem onClick={onCloseToLeft}>{t('tab.closeLeft')}</ContextMenuItem>
        <ContextMenuItem onClick={onCloseToRight}>{t('tab.closeRight')}</ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem onClick={onCloseAll} className="text-destructive focus:text-destructive">
          {t('tab.closeAll')}
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  )
}

function UnsavedChangesDialog({ onSave, onSaveNew }: { onSave: (tabId: string) => Promise<void>; onSaveNew: () => void }) {
  const { t } = useI18n()
  const { pendingClose, confirmClose, tabs } = useEditorStore()
  const [saving, setSaving] = useState(false)

  const tab = pendingClose ? tabs.find((t) => t.id === pendingClose.tabId) : null

  if (!pendingClose || !tab) return null

  const handleSave = async () => {
    // New query without savedQueryId — open SaveQueryModal instead and cancel the close
    if (tab.kind === 'query' && !tab.savedQueryId) {
      confirmClose('cancel')
      onSaveNew()
      return
    }
    setSaving(true)
    try {
      await onSave(tab.id)
      confirmClose('discard')
    } catch {
      // Not saved (the error is already shown): the tab stays open.
    } finally {
      setSaving(false)
    }
  }

  return (
    <Dialog open onOpenChange={(o) => { if (!o) confirmClose('cancel') }}>
      <DialogContent className="sm:max-w-md bg-card border-border-subtle">
        <DialogHeader>
          <DialogTitle className="text-base">{t('unsaved.title')}</DialogTitle>
        </DialogHeader>
        <p className="text-sm text-muted-foreground">
          {t('unsaved.message', { name: tab.name })}
        </p>
        <DialogFooter className="gap-2 sm:gap-0">
          <Button variant="ghost" onClick={() => confirmClose('cancel')}>
            {t('unsaved.cancel')}
          </Button>
          <Button variant="outline" onClick={() => confirmClose('discard')}>
            {t('unsaved.dontSave')}
          </Button>
          <Button onClick={handleSave} disabled={saving}>
            {saving && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t('unsaved.save')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

// ── Unified tab bar (query + table tabs together) ────────────────────────
function UnifiedTabBar({ onSave, onSaveAs }: { onSave: () => void; onSaveAs: () => void }) {
  const { t } = useI18n()
  const { tabs, activeTabId, setActiveTab, addTab, closeTab, closeOthers, closeToLeft, closeToRight, closeAll, reorderTabs, executeQuery, executeSelection, selection, activeConnectionId } = useEditorStore()
  const activeTab = tabs.find((t) => t.id === activeTabId)
  const isRunning = activeTab?.result.status === 'running'
  const connCache = useQueryClient().getQueryData<{ connections: Connection[] }>(['connections'])
  const isProdEnv = connCache?.connections.find((c) => c.id === activeConnectionId)?.environment?.toLowerCase() === 'prod'

  const sensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 6 } }),
  )

  const handleDragEnd = (e: DragEndEvent) => {
    const { active, over } = e
    if (over && active.id !== over.id) {
      reorderTabs(String(active.id), String(over.id))
    }
  }

  return (
    <div className="flex items-stretch h-9 border-b border-border-subtle bg-surface flex-shrink-0">
      <DndContext sensors={sensors} collisionDetection={closestCenter} onDragEnd={handleDragEnd}>
        <SortableContext items={tabs.map((t) => t.id)} strategy={horizontalListSortingStrategy}>
          <div
            className="flex items-stretch min-w-0 flex-1 overflow-x-auto overflow-y-hidden"
            onWheel={(e) => {
              if (e.deltaY !== 0) {
                e.currentTarget.scrollLeft += e.deltaY
                e.preventDefault()
              }
            }}
          >
            {tabs.map((tab) => (
              <SortableTab
                key={tab.id}
                tab={tab}
                isActive={tab.id === activeTabId}
                isProd={isProdEnv}
                onActivate={() => setActiveTab(tab.id)}
                onClose={() => closeTab(tab.id)}
                onCloseOthers={() => closeOthers(tab.id)}
                onCloseToLeft={() => closeToLeft(tab.id)}
                onCloseToRight={() => closeToRight(tab.id)}
                onCloseAll={closeAll}
              />
            ))}

            <Tooltip>
              <TooltipTrigger asChild>
                <button
                  onClick={addTab}
                  className="flex items-center justify-center px-2 text-text-muted hover:text-foreground hover:bg-surface-raised transition-colors flex-shrink-0"
                >
                  <Plus className="h-3.5 w-3.5" />
                </button>
              </TooltipTrigger>
              <TooltipContent>{t('tab.newTooltip')}</TooltipContent>
            </Tooltip>
          </div>
        </SortableContext>
      </DndContext>

      {/* Right-side actions */}
      <div className="flex items-center gap-1 px-2 border-l border-border-subtle flex-shrink-0">
        {!activeConnectionId && (
          <span className="text-[11px] text-text-muted hidden sm:block mr-1">{t('editor.selectConnection')}</span>
        )}
        <Tooltip>
          <TooltipTrigger asChild>
            <Button variant="ghost" size="sm" onClick={() => setHistoryOpen(true)} className="h-7 w-7 p-0" aria-label={t('history.title')}>
              <History className="h-3.5 w-3.5" />
            </Button>
          </TooltipTrigger>
          <TooltipContent>{t('history.tooltip')}</TooltipContent>
        </Tooltip>
        {(activeTab?.kind === 'query' || activeTab?.kind === 'function') && (
          <div className="flex items-center">
            <Tooltip>
              <TooltipTrigger asChild>
                <Button variant="ghost" size="sm" onClick={onSave}
                  className={cn('gap-1.5 h-6 px-2 text-xs', (activeTab.savedQueryId || activeTab.kind === 'function') && 'rounded-r-none')}>
                  <Save className="h-3 w-3" />
                  <span className="hidden sm:inline">{t('editor.save')}</span>
                </Button>
              </TooltipTrigger>
              <TooltipContent>{t('editor.saveTooltip')}</TooltipContent>
            </Tooltip>
            {(activeTab.savedQueryId || activeTab.kind === 'function') && (
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button variant="ghost" size="sm"
                    className="h-6 w-6 p-0 rounded-l-none border-l border-border-subtle">
                    <ChevronDown className="h-3 w-3" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                  <DropdownMenuItem className="gap-2 text-xs" onClick={onSaveAs}>
                    <Save className="h-3.5 w-3.5" />
                    {t('editor.saveAs')}
                    <span className="ml-auto text-text-muted text-[10px]">{t('editor.saveAsTooltip')}</span>
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            )}
          </div>
        )}
        {activeTab?.kind === 'query' && <QueryBuilderButton />}
        {activeTab?.kind === 'query' && <ExplainButton />}
        {activeTab?.kind === 'query' && <ExplainQueryButton />}
        {(activeTab?.kind === 'query' || activeTab?.kind === 'function') && (
          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                size="sm"
                onClick={() => {
                  if (activeTab?.kind === 'function') {
                    const args = activeTab.functionParams.map((p) => {
                      if (p.value === '' || p.value.toUpperCase() === 'NULL') return 'NULL'
                      if (['int', 'integer', 'bigint', 'numeric', 'float', 'double'].some((t) => p.type.toLowerCase().includes(t))) return p.value
                      return `'${p.value.replace(/'/g, "''")}'`
                    }).join(', ')
                    void useEditorStore.getState().executeSql(`SELECT * FROM ${activeTab.name}(${args})`)
                  } else {
                    selection ? executeSelection() : executeQuery()
                  }
                }}
                disabled={!activeConnectionId || isRunning}
                className="gap-1.5 h-6 px-2.5 text-xs"
              >
                {isRunning ? <Loader2 className="h-3 w-3 animate-spin" /> : <Play className="h-3 w-3" />}
                <span className="hidden sm:inline">{selection ? t('editor.executeSelection') : t('editor.execute')}</span>
              </Button>
            </TooltipTrigger>
            <TooltipContent>{activeConnectionId ? t('editor.executeTooltip') : t('editor.selectConnection')}</TooltipContent>
          </Tooltip>
        )}

      </div>
    </div>
  )
}

// ── Unified editor area — tab bar + content ──────────────────────────────
// ── Function editor with parameters panel ───────────────────────────────
function FunctionEditor() {
  const { t } = useI18n()
  const { tabs, activeTabId, activeConnectionId, executeSql, setFunctionParams } = useEditorStore()
  const activeTab = tabs.find((t) => t.id === activeTabId)
  const params = activeTab?.functionParams ?? []
  const funcName = activeTab?.name ?? ''

  const updateParam = (i: number, value: string) => {
    const next = [...params]
    next[i] = { ...next[i]!, value }
    setFunctionParams(next)
  }

  const addParam = () => {
    setFunctionParams([...params, { name: `param_${params.length + 1}`, type: 'text', value: '' }])
  }

  const removeParam = (i: number) => {
    setFunctionParams(params.filter((_, j) => j !== i))
  }

  const buildFunctionSql = useCallback(() => {
    const args = params.map((p) => {
      if (p.value === '' || p.value.toUpperCase() === 'NULL') return 'NULL'
      if (p.type.toLowerCase().includes('int') || p.type.toLowerCase().includes('numeric') || p.type.toLowerCase().includes('float') || p.type.toLowerCase().includes('double')) {
        return p.value
      }
      return `'${p.value.replace(/'/g, "''")}'`
    }).join(', ')
    return `SELECT * FROM ${funcName}(${args})`
  }, [params, funcName])

  // Intercept Ctrl+Enter to execute function with params
  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
        e.preventDefault()
        if (!activeConnectionId) return
        void executeSql(buildFunctionSql())
      }
    }
    window.addEventListener('keydown', handler)
    return () => window.removeEventListener('keydown', handler)
  }, [activeConnectionId, buildFunctionSql, executeSql])

  const updateParamType = (i: number, type: string) => {
    const next = [...params]
    next[i] = { ...next[i]!, type }
    setFunctionParams(next)
  }

  return (
    <div className="flex flex-col h-full overflow-hidden">
      {/* Parameters panel */}
      <div className="border-b border-border-subtle bg-surface px-3 py-2 space-y-2 flex-shrink-0">
        {params.map((p, i) => (
          <div key={i} className="flex items-center gap-1.5">
            <span className="text-xs text-text-muted font-mono min-w-[80px] truncate">{p.name}</span>
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button variant="outline" size="sm" className="h-7 px-2 text-[10px] font-mono text-text-muted/70 gap-1 min-w-[70px] justify-between">
                  {p.type}
                  <ChevronDown className="h-2.5 w-2.5 opacity-50" />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent>
                {['text', 'integer', 'bigint', 'numeric', 'boolean', 'date', 'timestamp', 'uuid', 'jsonb'].map((t) => (
                  <DropdownMenuItem key={t} className="text-xs font-mono" onClick={() => updateParamType(i, t)}>{t}</DropdownMenuItem>
                ))}
              </DropdownMenuContent>
            </DropdownMenu>
            <Input
              value={p.value}
              onChange={(e) => updateParam(i, e.target.value)}
              placeholder="NULL"
              className="h-7 text-xs flex-1 min-w-[100px]"
            />
            <Button variant="ghost" size="sm" className="h-7 w-7 p-0" onClick={() => removeParam(i)}>
              <X className="h-3.5 w-3.5" />
            </Button>
          </div>
        ))}
        <div className="flex items-center gap-2">
          <Button variant="ghost" size="sm" className="h-7 text-xs gap-1" onClick={addParam}>
            <Plus className="h-3 w-3" />
            {t('fn.addParam')}
          </Button>
        </div>
      </div>

      {/* SQL source (read-only view) */}
      <div className="flex-1 min-h-0 overflow-hidden">
        <SqlEditor />
      </div>
    </div>
  )
}

function UnifiedEditorArea({ onSaveNew, onSaveAs }: { onSaveNew: () => void; onSaveAs: () => void }) {
  const { t } = useI18n()
  const { tabs, activeTabId, activeConnectionId, addTab, closeTab, reloadTab } = useEditorStore()
  const activeTab = tabs.find((t) => t.id === activeTabId)
  const qcRef = useRef(useQueryClient())

  const handleSave = useCallback(() => {
    if (activeTab?.kind === 'function') {
      // Function → execute CREATE OR REPLACE to update in DB
      if (!activeConnectionId || !activeTab.sql.trim()) return
      useEditorStore.getState().executeSql(activeTab.sql, { split: false }).then((ok) => {
        qcRef.current.invalidateQueries({ queryKey: ['schema', activeConnectionId] })
        if (ok) toast.success(t('sq.saved'))
      })
      return
    }
    if (activeTab?.kind !== 'query') return
    if (activeTab.savedQueryId) {
      savedQueriesApi.update(activeTab.savedQueryId, { sql: activeTab.sql }).then(() => {
        qcRef.current.invalidateQueries({ queryKey: ['saved-queries'] })
        useEditorStore.getState().markSaved()
        toast.success(t('sq.saved'))
      })
    } else {
      onSaveNew()
    }
  }, [activeTab, activeConnectionId, onSaveNew])

  const saveTabById = useCallback(async (tabId: string) => {
    const tab = useEditorStore.getState().tabs.find((t) => t.id === tabId)
    if (!tab) return

    if (tab.kind === 'api') {
      if (!(await saveApiTab(tabId, qcRef.current, { saved: t('api.saved') }))) throw new Error('not saved')
      return
    }

    if (tab.kind === 'function') {
      const connId = tab.connectionId ?? activeConnectionId
      if (!connId || !tab.sql.trim()) return
      const ok = await useEditorStore.getState().executeSql(tab.sql, { split: false })
      qcRef.current.invalidateQueries({ queryKey: ['schema', connId] })
      if (ok) toast.success(t('sq.saved'))
      return
    }

    if (tab.kind !== 'query') return

    if (tab.savedQueryId) {
      await savedQueriesApi.update(tab.savedQueryId, { sql: tab.sql })
      qcRef.current.invalidateQueries({ queryKey: ['saved-queries'] })
      useEditorStore.setState((s) => ({
        tabs: s.tabs.map((t) => t.id === tabId ? { ...t, originalSql: t.sql } : t),
      }))
      toast.success(t('sq.saved'))
    } else {
      useEditorStore.setState((s) => ({
        tabs: s.tabs.map((t) => t.id === tabId ? { ...t, originalSql: t.sql } : t),
      }))
    }
  }, [activeConnectionId])

  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      const ctrl = e.ctrlKey || e.metaKey

      // Alt+N → new tab, Alt+W → close tab
      if (e.altKey && e.key === 'n') { e.preventDefault(); addTab(); return }
      if (e.altKey && e.key === 'w') { e.preventDefault(); closeTab(activeTabId); return }

      if (!ctrl) return
      if (e.key === 's' || e.key === 'S') {
        if (activeTab?.kind !== 'query' && activeTab?.kind !== 'function') return
        e.preventDefault()
        if (e.shiftKey) {
          onSaveAs()
        } else {
          handleSave()
        }
      }
    }
    window.addEventListener('keydown', handler)
    return () => window.removeEventListener('keydown', handler)
  }, [activeTab, activeTabId, activeConnectionId, handleSave, onSaveAs, reloadTab, closeTab, addTab])

  const { data: copilotInfo } = useCopilotInfo()
  const copilotOpen = useCopilotStore((s) => s.open) && !!copilotInfo?.enabled
  const chatOpen = useEditorStore((s) => s.chatOpen)
  const setChatOpen = useEditorStore((s) => s.setChatOpen)

  useEffect(() => {
    if (chatOpen) setCopilotOpen(false)
  }, [chatOpen])
  useEffect(() => {
    if (copilotOpen) setChatOpen(false)
  }, [copilotOpen, setChatOpen])

  return (
    <div className="flex flex-col h-full overflow-hidden">
      <UnifiedTabBar onSave={handleSave} onSaveAs={onSaveAs} />

      <div className="flex-1 min-h-0 overflow-hidden">
        <ResizablePanelGroup direction="horizontal" autoSaveId={(copilotOpen || chatOpen) ? 'dblumi-h-split' : 'dblumi-h'}>
          <ResizablePanel defaultSize={(copilotOpen || chatOpen) ? 70 : 100} minSize={40} id="main-area">
            {activeTab?.kind === 'query' && (
              <ResizablePanelGroup direction="vertical" autoSaveId="dblumi-v">
                <ResizablePanel defaultSize={50} minSize={20} id="editor">
                  <SqlEditor onSave={handleSave} />
                </ResizablePanel>
                <ResizableHandle withHandle />
                <ResizablePanel defaultSize={50} minSize={15} id="results">
                  <ResultsTable onOpenCopilot={() => setCopilotOpen(true)} />
                </ResizablePanel>
              </ResizablePanelGroup>
            )}

            {activeTab?.kind === 'table' && (
              <ResultsTable onOpenCopilot={() => setCopilotOpen(true)} />
            )}

            {activeTab?.kind === 'function' && (
              <ResizablePanelGroup direction="vertical" autoSaveId="dblumi-fn-v">
                <ResizablePanel defaultSize={50} minSize={20} id="fn-editor">
                  <FunctionEditor />
                </ResizablePanel>
                <ResizableHandle withHandle />
                <ResizablePanel defaultSize={50} minSize={15} id="fn-results">
                  <ResultsTable onOpenCopilot={() => setCopilotOpen(true)} />
                </ResizablePanel>
              </ResizablePanelGroup>
            )}

            {activeTab?.kind === 'api' && <ApiRequestEditor key={activeTab.id} tab={activeTab} />}

            {!activeTab && (
              <div className="flex items-center justify-center h-full text-muted-foreground text-sm">
                {t('editor.createOrExplore')}
              </div>
            )}
          </ResizablePanel>

          {(copilotOpen || chatOpen) && (
            <>
              <ResizableHandle withHandle />
              <ResizablePanel defaultSize={30} minSize={20} maxSize={50} id="right-panel">
                {copilotOpen && <CopilotPanel onClose={() => setCopilotOpen(false)} />}
                {chatOpen && !copilotOpen && (
                  <CollabChat
                    queryId={activeTab?.savedQueryId ?? ''}
                    queryName={activeTab?.name ?? ''}
                    onClose={() => setChatOpen(false)}
                  />
                )}
              </ResizablePanel>
            </>
          )}
        </ResizablePanelGroup>
      </div>
      <UnsavedChangesDialog onSave={saveTabById} onSaveNew={onSaveNew} />
    </div>
  )
}

// ── Copilot toggle, in the top bar ──────────────────────────────────────
/** Opens or closes the copilot — also with Ctrl/⌘ J, wherever the focus is. `onOpen`: brings the editor, where it lives. */
function CopilotToggle({ onOpen }: { onOpen: () => void }) {
  const { t } = useI18n()
  const { data: copilotInfo } = useCopilotInfo()
  const enabled = !!copilotInfo?.enabled
  const copilotOpen = useCopilotStore((s) => s.open) && enabled
  const toggle = useCallback(() => {
    const next = !useCopilotStore.getState().open
    if (next) onOpen()
    setCopilotOpen(next)
  }, [onOpen])

  // Caught before the editor (capture) and whatever the keyboard layout (`code`).
  useEffect(() => {
    if (!enabled) return
    const handler = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && (e.code === 'KeyJ' || e.key.toLowerCase() === 'j')) {
        e.preventDefault()
        e.stopPropagation()
        toggle()
      }
    }
    window.addEventListener('keydown', handler, true)
    return () => window.removeEventListener('keydown', handler, true)
  }, [enabled, toggle])

  if (!enabled) return null
  return (
    <TooltipProvider delayDuration={300}>
    <Tooltip>
      <TooltipTrigger asChild>
        {copilotOpen ? (
          // Open: a quiet pressed pill — it says the copilot is there, and closes it.
          <button
            type="button"
            onClick={toggle}
            aria-pressed
            className="inline-flex h-7 items-center gap-1.5 rounded-full bg-violet-500/10 pl-2.5 pr-1.5 text-xs font-medium text-violet-300 ring-1 ring-inset ring-violet-500/25 transition-colors hover:bg-violet-500/15 [[data-theme=light]_&]:text-violet-700"
          >
            <CopilotStar size={14} />
            <span className="hidden sm:inline">{t('copilot.ask')}</span>
            <kbd className="hidden rounded-md bg-violet-500/15 px-1.5 py-0.5 font-mono text-[10px] md:inline">{COPILOT_SHORTCUT}</kbd>
          </button>
        ) : (
          <button
            type="button"
            onClick={toggle}
            aria-pressed={false}
            className="group inline-flex h-7 items-center rounded-full bg-gradient-to-r from-violet-500/70 via-fuchsia-400/60 to-primary/70 p-px shadow-[0_6px_20px_-10px_rgba(124,58,237,0.6)] transition-shadow hover:shadow-[0_8px_26px_-8px_rgba(124,58,237,0.7)]"
          >
            <span className="inline-flex h-full items-center gap-1.5 rounded-full bg-surface/95 pl-2.5 pr-1.5 text-xs font-medium text-foreground transition-colors group-hover:bg-surface/85">
              <CopilotStar size={14} className="transition-transform group-hover:rotate-12" />
              <span className="hidden sm:inline">{t('copilot.ask')}</span>
              <kbd className="hidden rounded-md bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground md:inline">{COPILOT_SHORTCUT}</kbd>
            </span>
          </button>
        )}
      </TooltipTrigger>
      <TooltipContent>{copilotOpen ? t('copilot.closeTooltip') : t('copilot.tooltip')} ({COPILOT_SHORTCUT})</TooltipContent>
    </Tooltip>
    </TooltipProvider>
  )
}

// ── Inner shell — needs useSidebar() which requires SidebarProvider ─────
function AppShellInner({
  connections,
  page,
  setPage,
  saveOpen,
  setSaveOpen,
  connModalOpen,
  setConnModalOpen,
}: {
  connections: Connection[]
  page: NavPage
  setPage: (p: NavPage) => void
  saveOpen: boolean
  setSaveOpen: (v: boolean) => void
  connModalOpen: boolean
  setConnModalOpen: (v: boolean) => void
}) {
  const { user, logout: rawLogout } = useAuthStore()
  const canCreateConnection = can(user, 'create_connections')
  const canTasks = !!user?.isAdmin
  const adminAccess = adminAccessOf(user)
  const { activeConnectionId, setActiveConnection, setConnectionDrivers } = useEditorStore()
  // The editor store builds table queries, splits statements and writes grid
  // edits in the connection's own language: it needs every connection's driver.
  useEffect(() => {
    setConnectionDrivers(Object.fromEntries(connections.map((c) => [c.id, c.driver])))
  }, [connections, setConnectionDrivers])
  const { state, isMobile, setOpenMobile } = useSidebar()
  const isCollapsed = state === 'collapsed'
  const { t, locale, setLocale } = useI18n()
  const theme = useThemeStore((s) => s.theme)
  const preference = useThemeStore((s) => s.preference)
  const setTheme = useThemeStore((s) => s.setTheme)
  const [changePasswordOpen, setChangePasswordOpen] = useState(false)
  const [importTarget, setImportTarget] = useState<DbTarget | null>(null)
  const activeDatabase = useEditorStore((s) => s.activeDatabase)
  const [syncOpen, setSyncOpen] = useState(false)
  const [syncPreset, setSyncPreset] = useState<SyncPreset | null>(null)
  // A tab opened or picked from the explorer brings the editor back over the overview or the administration.
  const activeTabId = useEditorStore((s) => s.activeTabId)
  const tabCount = useEditorStore((s) => s.tabs.length)
  const tabsSeen = useRef(false)
  useEffect(() => {
    if (!tabsSeen.current) { tabsSeen.current = true; return }
    setPage('sql-editor')
  }, [activeTabId, tabCount, setPage])
  const qc = useQueryClient()

  const logout = useCallback(async () => {
    await rawLogout()
    qc.clear()
    setActiveConnection(null)
  }, [rawLogout, qc, setActiveConnection])

  const [editingConn, setEditingConn] = useState<Connection | undefined>()
  const [deleteConfirmConn, setDeleteConfirmConn] = useState<Connection | null>(null)

  const deleteMutation = useMutation({
    mutationFn: (id: string) => connectionsApi.delete(id),
    onSuccess: (_, id) => {
      qc.invalidateQueries({ queryKey: ['connections'] })
      qc.invalidateQueries({ queryKey: ['api-collections'] })
      // The tabs of a deleted API collection have nothing left to save into.
      useEditorStore.getState().closeApiCollectionTabs(id)
      if (activeConnectionId === id) setActiveConnection(null)
      setDeleteConfirmConn(null)
    },
  })

  return (
    <>
      <Sidebar collapsible="icon">
        <SidebarContent className="overflow-hidden">
          <SidebarGroup className="flex-1 min-h-0 overflow-hidden p-0">
            <SidebarGroupContent className="flex flex-col flex-1 min-h-0 overflow-hidden">
              <DbExplorer
                connections={connections}
                onNewConnection={canCreateConnection ? () => { setEditingConn(undefined); setConnModalOpen(true) } : undefined}
                onEditConnection={(conn) => { setEditingConn(conn); setConnModalOpen(true) }}
                onDeleteConnection={setDeleteConfirmConn}
                onImport={setImportTarget}
                onSync={(preset) => { setSyncPreset(preset ?? null); setSyncOpen(true) }}
                onOverview={(target) => { setActiveConnection(target.connectionId, target.database); setPage('overview') }}
              />
            </SidebarGroupContent>
          </SidebarGroup>
        </SidebarContent>

        {/* ═══ Footer — User ═══ */}
        <SidebarFooter>
          <SidebarMenu>
            <SidebarMenuItem>
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <SidebarMenuButton
                    size="lg"
                    className="data-[state=open]:bg-sidebar-accent data-[state=open]:text-sidebar-accent-foreground"
                  >
                    <span className="flex h-7 w-7 items-center justify-center rounded-lg bg-primary/10 text-xs font-bold text-primary flex-shrink-0">
                      {user?.name?.charAt(0).toUpperCase() ?? '?'}
                    </span>
                    <div className="grid flex-1 text-left text-sm leading-tight">
                      <span className="truncate font-semibold">{user?.name}</span>
                      <span className="truncate text-xs text-muted-foreground">{user?.email}</span>
                    </div>
                    <ChevronsUpDown className="ml-auto size-4" />
                  </SidebarMenuButton>
                </DropdownMenuTrigger>
                <DropdownMenuContent
                  className="w-[var(--radix-dropdown-menu-trigger-width)] min-w-56"
                  side="top"
                  align="start"
                  sideOffset={4}
                >
                  <DropdownMenuLabel className="text-xs font-normal text-muted-foreground">
                    <div>{user?.email}</div>
                    <div className="text-[10px] text-text-muted mt-0.5 truncate">{userGroupsLabel(user, t)}</div>
                  </DropdownMenuLabel>
                  <DropdownMenuSeparator />
                  {canTasks && (
                    <DropdownMenuItem onClick={() => openTasks()} className="gap-2 cursor-pointer">
                      <CalendarClock className="h-4 w-4" />
                      {t('tasks.title')}
                    </DropdownMenuItem>
                  )}
                  <DropdownMenuItem onClick={() => { selectIntegrations({ kind: 'tokens' }); setPage('integrations') }} className="gap-2 cursor-pointer">
                    <Webhook className="h-4 w-4" />
                    {t('integrations.title')}
                  </DropdownMenuItem>
                  {adminAccess.any && (
                    <DropdownMenuItem onClick={() => setPage('admin')} className="gap-2 cursor-pointer">
                      <Settings2 className="h-4 w-4" />
                      {t('admin.title')}
                    </DropdownMenuItem>
                  )}
                  <DropdownMenuSeparator />
                  <DropdownMenuSub>
                    <DropdownMenuSubTrigger className="gap-2 cursor-pointer">
                      <Languages className="h-4 w-4" />
                      {t('user.language')}
                    </DropdownMenuSubTrigger>
                    <DropdownMenuSubContent>
                      <DropdownMenuItem onClick={() => setLocale('fr')} className="gap-2 cursor-pointer">
                        🇫🇷 {t('user.french')}
                        {locale === 'fr' && <Check className="h-3.5 w-3.5 ml-auto text-primary" />}
                      </DropdownMenuItem>
                      <DropdownMenuItem onClick={() => setLocale('en')} className="gap-2 cursor-pointer">
                        🇬🇧 {t('user.english')}
                        {locale === 'en' && <Check className="h-3.5 w-3.5 ml-auto text-primary" />}
                      </DropdownMenuItem>
                    </DropdownMenuSubContent>
                  </DropdownMenuSub>
                  <DropdownMenuSub>
                    <DropdownMenuSubTrigger className="gap-2 cursor-pointer">
                      {preference === 'system' ? <Monitor className="h-4 w-4" /> : theme === 'dark' ? <Moon className="h-4 w-4" /> : <Sun className="h-4 w-4" />}
                      {t('user.theme')}
                    </DropdownMenuSubTrigger>
                    <DropdownMenuSubContent>
                      <DropdownMenuItem onClick={() => setTheme('system')} className="gap-2 cursor-pointer">
                        <Monitor className="h-4 w-4" />
                        {t('user.theme.system')}
                        {preference === 'system' && <Check className="h-3.5 w-3.5 ml-auto text-primary" />}
                      </DropdownMenuItem>
                      <DropdownMenuItem onClick={() => setTheme('dark')} className="gap-2 cursor-pointer">
                        <Moon className="h-4 w-4" />
                        {t('user.theme.dark')}
                        {preference === 'dark' && <Check className="h-3.5 w-3.5 ml-auto text-primary" />}
                      </DropdownMenuItem>
                      <DropdownMenuItem onClick={() => setTheme('light')} className="gap-2 cursor-pointer">
                        <Sun className="h-4 w-4" />
                        {t('user.theme.light')}
                        {preference === 'light' && <Check className="h-3.5 w-3.5 ml-auto text-primary" />}
                      </DropdownMenuItem>
                    </DropdownMenuSubContent>
                  </DropdownMenuSub>
                  {user?.hasPassword && (
                    <DropdownMenuItem onClick={() => setChangePasswordOpen(true)} className="gap-2 cursor-pointer">
                      <KeyRound className="h-4 w-4" />
                      {t('auth.changePassword.title')}
                    </DropdownMenuItem>
                  )}
                  <DropdownMenuSeparator />
                  <DropdownMenuItem onClick={logout} className="gap-2 cursor-pointer">
                    <LogOut className="h-4 w-4" />
                    {t('auth.logout')}
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
              <ChangePasswordDialog open={changePasswordOpen} onOpenChange={setChangePasswordOpen} />
            </SidebarMenuItem>
          </SidebarMenu>
        </SidebarFooter>

        <SidebarRail />
      </Sidebar>

      {/* ═══ Main content area ═══ */}
      <SidebarInset className="min-w-0 overflow-hidden h-svh flex flex-col">
        {/* Top bar */}
        <header className="flex items-center h-10 px-3 gap-2 border-b border-border-subtle flex-shrink-0">
          <SidebarTrigger className="-ml-1" />
          <Separator orientation="vertical" className="h-4" />
          <button type="button" onClick={() => setPage('sql-editor')} aria-label={t('nav.sqlEditor')} className="rounded-sm focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring">
            <img src={theme === 'light' ? logoLight : logoDark} alt="dblumi" className="h-5" />
          </button>
          <div className="ml-auto flex items-center">
            <CopilotToggle onOpen={() => setPage('sql-editor')} />
          </div>
        </header>

        {/* Page content */}
        <div className="flex-1 min-h-0 min-w-0 overflow-hidden">
          {page === 'admin' && adminAccess.any ? (
            <AdminPage />
          ) : page === 'integrations' ? (
            <IntegrationsPage onClose={() => setPage('sql-editor')} />
          ) : page === 'overview' ? (
            <OverviewPage onNavigate={setPage} />
          ) : (
            <TooltipProvider delayDuration={300}>
              <UnifiedEditorArea onSaveNew={() => setSaveOpen(true)} onSaveAs={() => setSaveOpen(true)} />
            </TooltipProvider>
          )}
        </div>

        {/* Command palette */}
        <CommandPalette
          onSaveNew={() => setSaveOpen(true)}
          onSaveAs={() => setSaveOpen(true)}
          onNewConnection={canCreateConnection ? () => setConnModalOpen(true) : undefined}
          onImport={() => { if (activeConnectionId) setImportTarget({ connectionId: activeConnectionId, database: activeDatabase }) }}
          onSync={() => { setSyncPreset(null); setSyncOpen(true) }}
          setPage={setPage}
          canAdmin={adminAccess.any}
          canTasks={canTasks}
        />
        <QueryHistoryPanel connections={connections} onOpenEditor={() => setPage('sql-editor')} />

        {/* Modals */}
        <GuardrailModal />
        <QueryBuilderHost />
        {saveOpen && <SaveQueryModal onClose={() => setSaveOpen(false)} />}
        <ConnectionModal
          key={editingConn?.id ?? 'new'}
          open={connModalOpen}
          onClose={() => { setConnModalOpen(false); setEditingConn(undefined) }}
          editing={editingConn}
        />
        <ApiDialogsHost />
        {importTarget && (
          <ImportDialog
            open
            onOpenChange={(o) => { if (!o) setImportTarget(null) }}
            connectionId={importTarget.connectionId}
            database={importTarget.database ?? null}
            onComplete={() => {
              qc.invalidateQueries({ queryKey: ['schema', importTarget.connectionId] })
            }}
          />
        )}
        <SyncDialog open={syncOpen} onOpenChange={setSyncOpen} preset={syncPreset} />
        <CompareDialog />
        <ScheduledTasksDialog />
        <AiGenerateDialog />

        {/* Delete connection confirmation */}
        <Dialog open={deleteConfirmConn !== null} onOpenChange={(o) => { if (!o) setDeleteConfirmConn(null) }}>
          <DialogContent className="sm:max-w-sm bg-card border-border-subtle">
            <DialogHeader>
              <DialogTitle className="text-base">{t('conn.delete')}</DialogTitle>
            </DialogHeader>
            <p className="text-sm text-muted-foreground">
              {t('conn.deleteAction')} <span className="font-semibold text-foreground">{deleteConfirmConn?.name}</span> ?
              {t('conn.deleteConfirm')}
            </p>
            <div className="pt-2">
              <SlideToConfirm
                label={t('admin.slideToDelete')}
                confirmLabel={t('common.delete')}
                variant="destructive"
                disabled={deleteMutation.isPending}
                onConfirm={() => deleteConfirmConn && deleteMutation.mutate(deleteConfirmConn.id)}
              />
            </div>
            <DialogFooter>
              <Button variant="ghost" size="sm" onClick={() => setDeleteConfirmConn(null)}>
                {t('common.cancel')}
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      </SidebarInset>
    </>
  )
}

// ── Root export ─────────────────────────────────────────────────────────
export function AppShell() {
  useDynamicHead()
  const [page, setPage] = useState<NavPage>('sql-editor')
  const [saveOpen, setSaveOpen] = useState(false)
  const [connModalOpen, setConnModalOpen] = useState(false)

  const { data } = useQuery({
    queryKey: ['connections'],
    queryFn: connectionsApi.list,
  })
  const connections = data?.connections ?? []

  // The connection restored from the last visit may have been deleted or unshared since.
  useEffect(() => {
    const { activeConnectionId, setActiveConnection } = useEditorStore.getState()
    if (data && activeConnectionId && !data.connections.some((c) => c.id === activeConnectionId)) setActiveConnection(null)
  }, [data])

  return (
    <SidebarProvider>
      <AppShellInner
        connections={connections}
        page={page}
        setPage={setPage}
        saveOpen={saveOpen}
        setSaveOpen={setSaveOpen}
        connModalOpen={connModalOpen}
        setConnModalOpen={setConnModalOpen}
      />
    </SidebarProvider>
  )
}
