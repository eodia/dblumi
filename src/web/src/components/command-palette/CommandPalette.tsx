import { useCallback, useDeferredValue, useEffect, useId, useMemo, useRef, useState, type ReactNode } from 'react'
import { toast } from 'sonner'
import { useQueryClient } from '@tanstack/react-query'
import {
  ArrowLeftRight, Braces, CalendarClock, Columns3, Database, Eye, FileCode2, FileUp, Folder, GitCompareArrows, Globe,
  History, KeySquare, Languages, Layers, LayoutDashboard, Loader2, LogOut, Monitor, Moon, Play, Plus, RefreshCw, Save, Search,
  Settings2, SquareTerminal, Sun, Table2, Upload, Webhook, X,
} from 'lucide-react'
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog'
import { ConnectionGlyph } from '@/components/ui/driver-icon'
import { MethodBadge } from '@/components/api/common'
import { openApiDialog } from '@/components/api/api.store'
import { openRequest } from '@/components/api/actions'
import { openTasks } from '@/components/tasks/tasks.store'
import { selectIntegrations } from '@/components/integrations/integrations.store'
import { hasDatabaseLevel, useDeepCatalog, useWarming, type DeepCatalog } from '@/components/explorer/deep-index'
import { setHistoryOpen } from '@/stores/history.store'
import { openCompare } from '@/stores/compare.store'
import { useEditorStore } from '@/stores/editor.store'
import { useAuthStore } from '@/stores/auth.store'
import { useThemeStore } from '@/stores/theme.store'
import { isPaletteKey, revealInExplorer, usePalette } from '@/stores/palette.store'
import { savedQueriesApi } from '@/api/saved-queries'
import { connectionsApi, type SchemaTable } from '@/api/connections'
import { frecency, highlights, prepare, remember, runsOf, scoreOf, tokensOf, visits, type Prepared } from '@/lib/search'
import { useI18n, type TranslationKey } from '@/i18n'
import { cn } from '@/lib/utils'

type NavPage = 'overview' | 'tables' | 'sql-editor' | 'admin' | 'integrations'

type Props = {
  onSaveNew: () => void
  onSaveAs: () => void
  /** Absent without the `create_connections` right. */
  onNewConnection?: (() => void) | undefined
  onImport: () => void
  onSync: () => void
  setPage: (p: NavPage) => void
  canAdmin: boolean
  canTasks: boolean
}

/** What the palette lists: everything, or one kind — a click, or a prefix typed first. */
type Filter = 'all' | 'objects' | 'api' | 'commands'
const PREFIXES: Record<string, Filter> = { '#': 'objects', '@': 'api', '>': 'commands' }
const FILTERS: Array<{ id: Filter; label: TranslationKey; prefix: string | null }> = [
  { id: 'all', label: 'cmd.filter.all', prefix: null },
  { id: 'objects', label: 'cmd.filter.objects', prefix: '#' },
  { id: 'api', label: 'cmd.filter.api', prefix: '@' },
  { id: 'commands', label: 'cmd.filter.commands', prefix: '>' },
]

type Group = 'top' | 'recent' | 'tabs' | 'connections' | 'databases' | 'tables' | 'columns' | 'queries' | 'api' | 'commands' | 'more'
const GROUP_TITLES: Record<Group, TranslationKey> = {
  top: 'cmd.group.top',
  recent: 'cmd.group.recent',
  tabs: 'cmd.group.tabs',
  connections: 'cmd.connections',
  databases: 'cmd.group.databases',
  tables: 'cmd.group.tables',
  columns: 'cmd.group.columns',
  queries: 'cmd.savedQueries',
  api: 'cmd.group.api',
  commands: 'cmd.actions',
  more: 'cmd.group.top',
}
/** The order the groups are drawn in, whatever their scores: a list that holds still. */
const GROUP_ORDER: Group[] = ['tabs', 'connections', 'databases', 'tables', 'columns', 'queries', 'api', 'commands']
const FILTER_OF: Partial<Record<Group, Filter>> = {
  connections: 'objects', databases: 'objects', tables: 'objects', columns: 'objects', queries: 'objects', api: 'api', commands: 'commands',
}

/** Searching inside a connection, a database, a table or a collection — Tab on it. */
type Scope = { key: string; label: string; kind: 'connection' | 'database' | 'table' | 'collection' }

/** What the right-hand pane shows of the highlighted result. */
type Detail =
  | { kind: 'table'; table: SchemaTable }
  | { kind: 'code'; text: string }
  | { kind: 'text'; text: string }

type Item = {
  key: string
  group: Group
  title: string
  subtitle?: string | undefined
  icon: ReactNode
  searchable: Prepared
  /** Ranks among equals: a tab or a table above a column. */
  weight: number
  run: () => void
  /** The scope keys it lives in. */
  within?: string[]
  /** Tab searches inside it. */
  scope?: Scope
  shortcut?: string
  detail?: Detail
  /** Not remembered among the recents (the commands that toggle something). */
  forget?: boolean
}

/** Columns: only inside a table (Tab on it) — thousands otherwise. */
const MAX_PER_GROUP = { all: 5, scoped: 80 }
const SEP = '\u001f'

export function CommandPalette(props: Props) {
  const open = usePalette((s) => s.open)
  const opened = usePalette((s) => s.opened)

  // Ctrl+K anywhere, before an editor under the focus takes it.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!isPaletteKey(e)) return
      e.preventDefault()
      e.stopPropagation()
      usePalette.getState().toggle()
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [])

  return (
    <Dialog open={open} onOpenChange={(o) => { if (!o) usePalette.getState().hide() }}>
      {open && <Palette key={opened} {...props} />}
    </Dialog>
  )
}

function Palette({ onSaveNew, onSaveAs, onNewConnection, onImport, onSync, setPage, canAdmin, canTasks }: Props) {
  const { t, locale, setLocale } = useI18n()
  const qc = useQueryClient()
  const initial = usePalette.getState().initial
  const startFilter = PREFIXES[initial.charAt(0)]
  const [filter, setFilter] = useState<Filter>(startFilter ?? 'all')
  const [query, setQuery] = useState(startFilter ? initial.slice(1) : initial)
  const [scope, setScope] = useState<Scope | null>(null)
  const [activeKey, setActiveKey] = useState<string | null>(null)
  const input = useRef<HTMLInputElement>(null)
  const list = useRef<HTMLDivElement>(null)
  const ran = useRef(false)
  const listId = useId()
  const catalog = useDeepCatalog(true)
  const warming = useWarming()
  const deferred = useDeferredValue(query)
  const tokens = useMemo(() => tokensOf(deferred), [deferred])

  const editor = useEditorStore()
  const { tabs, activeTabId, activeConnectionId, selection } = editor
  const rawLogout = useAuthStore((s) => s.logout)
  const setTheme = useThemeStore((s) => s.setTheme)

  const onClose = () => usePalette.getState().hide()

  // ── What can be found ───────────────────────────────────────────────────────

  const commands = useMemo<Item[]>(() => {
    const activeTab = tabs.find((x) => x.id === activeTabId)
    const cmd = (id: string, title: string, icon: ReactNode, run: () => void, extra: Partial<Item> = {}): Item => ({
      key: `cmd:${id}`, group: 'commands', title, icon, run, weight: 0, searchable: prepare({ title, keywords: extra.subtitle ?? '' }), ...extra,
    })
    const ic = (I: typeof Plus) => <I className="h-4 w-4" />
    const out: Item[] = [
      cmd('new-query', t('cmd.newQuery'), ic(Plus), () => editor.addTab(), { shortcut: 'Alt+N' }),
    ]
    if (activeTab?.kind === 'query') {
      out.push(
        cmd('save', t('cmd.save'), ic(Save), () => {
          if (activeTab.savedQueryId) {
            savedQueriesApi.update(activeTab.savedQueryId, { sql: activeTab.sql }).then(() => {
              void qc.invalidateQueries({ queryKey: ['saved-queries'] })
              toast.success(t('sq.saved'))
            }).catch((err: unknown) => toast.error(err instanceof Error ? err.message : String(err)))
          } else onSaveNew()
        }, { shortcut: 'Ctrl+S' }),
        cmd('save-as', t('cmd.saveAs'), ic(Save), onSaveAs, { shortcut: 'Ctrl+Shift+S' }),
        cmd('execute', selection ? t('cmd.executeSelection') : t('cmd.execute'), ic(Play), () => (selection ? editor.executeSelection() : editor.executeQuery()), { shortcut: 'Ctrl+Enter' }),
      )
    }
    if (activeTab && activeTab.kind !== 'api') out.push(cmd('refresh', t('cmd.refresh'), ic(RefreshCw), () => void editor.reloadTab()))
    if (onNewConnection) {
      out.push(cmd('new-connection', t('cmd.newConnection'), ic(Database), onNewConnection))
      out.push(cmd('new-collection', t('api.newCollection'), ic(Globe), () => openApiDialog({ kind: 'collection', editing: null })))
    }
    out.push(cmd('import-collection', t('api.importCollection'), ic(Upload), () => openApiDialog({ kind: 'import', collectionId: null })))
    if (activeConnectionId) out.push(cmd('import', t('import.title'), ic(FileUp), onImport))
    out.push(
      cmd('sync', t('sync.title'), ic(ArrowLeftRight), onSync),
      cmd('compare', t('compare.title'), ic(GitCompareArrows), () => openCompare({ mode: 'schema' })),
      cmd('history', t('history.title'), ic(History), () => setHistoryOpen(true)),
      cmd('overview', t('nav.overview'), ic(LayoutDashboard), () => setPage('overview')),
      cmd('editor', t('nav.sqlEditor'), ic(SquareTerminal), () => setPage('sql-editor')),
      cmd('integrations', t('integrations.title'), ic(Webhook), () => { selectIntegrations({ kind: 'start' }); setPage('integrations') }),
      cmd('integration-tokens', t('tokens.menu'), ic(KeySquare), () => { selectIntegrations({ kind: 'tokens' }); setPage('integrations') }),
    )
    if (canAdmin) out.push(cmd('admin', t('admin.title'), ic(Settings2), () => setPage('admin')))
    if (canTasks) out.push(cmd('tasks', t('tasks.title'), ic(CalendarClock), () => openTasks()))
    out.push(
      cmd('theme-dark', `${t('user.theme')} : ${t('user.theme.dark')}`, ic(Moon), () => setTheme('dark'), { forget: true }),
      cmd('theme-light', `${t('user.theme')} : ${t('user.theme.light')}`, ic(Sun), () => setTheme('light'), { forget: true }),
      cmd('theme-system', `${t('user.theme')} : ${t('user.theme.system')}`, ic(Monitor), () => setTheme('system'), { forget: true }),
      cmd('lang', `${t('user.language')} : ${locale === 'fr' ? t('user.english') : t('user.french')}`, ic(Languages), () => setLocale(locale === 'fr' ? 'en' : 'fr'), { forget: true }),
      cmd('logout', t('auth.logout'), ic(LogOut), () => { void rawLogout().then(() => qc.clear()) }, { forget: true }),
    )
    return out
  }, [t, tabs, activeTabId, selection, activeConnectionId, onNewConnection, onSaveNew, onSaveAs, onImport, onSync, setPage, canAdmin, canTasks, locale, setLocale, setTheme, rawLogout, qc, editor])

  const tabItems = useMemo<Item[]>(() => tabs.map((tab) => {
    const conn = catalog.connections.find((c) => c.id === (tab.api?.collectionId ?? tab.connectionId))
    const subtitle = [conn?.name, tab.database].filter(Boolean).join(' \u203a ')
    return {
      key: `tab:${tab.id}`,
      group: 'tabs' as const,
      title: tab.name,
      subtitle: subtitle || undefined,
      icon: tab.kind === 'api' && tab.api ? <MethodBadge method={tab.api.spec.method} className="w-auto text-[8px]" />
        : tab.kind === 'table' ? <Table2 className="h-4 w-4" />
        : tab.kind === 'function' ? <Braces className="h-4 w-4" />
        : <SquareTerminal className="h-4 w-4" />,
      searchable: prepare({ title: tab.name, context: subtitle }),
      weight: 4,
      forget: true,
      run: () => useEditorStore.getState().setActiveTab(tab.id),
    }
  }), [tabs, catalog.connections])

  const objects = useMemo(() => buildObjects(catalog, activeConnectionId), [catalog, activeConnectionId])

  /** A table's columns, inside it only. */
  const columns = useMemo<Item[]>(() => {
    if (scope?.kind !== 'table') return []
    const table = objects.find((i) => i.key === scope.key)
    if (table?.detail?.kind !== 'table') return []
    const tb = table.detail.table
    return tb.columns.map((col) => ({
      key: `col:${scope.key}${SEP}${col.name}`,
      group: 'columns' as const,
      title: col.name,
      subtitle: col.dataType,
      icon: <Columns3 className="h-4 w-4" />,
      searchable: prepare({ title: col.name, keywords: col.dataType }),
      weight: col.primaryKey ? 3 : 0,
      within: [scope.key],
      forget: true,
      run: table.run,
    }))
  }, [scope, objects])

  const all = useMemo(() => [...tabItems, ...objects, ...columns, ...commands], [tabItems, objects, columns, commands])
  const byKey = useMemo(() => new Map(all.map((i) => [i.key, i])), [all])

  // ── What is shown ──────────────────────────────────────────────────────────

  const inFilter = useCallback((item: Item) => {
    if (scope) return item.within?.includes(scope.key) ?? false
    if (filter === 'all') return true
    return FILTER_OF[item.group] === filter
  }, [scope, filter])

  const layout = useMemo(() => {
    const memory = new Map(visits().map((v) => [v.key, v]))
    const now = Date.now()
    const sections: Array<{ group: Group; items: Item[] }> = []
    const cap = scope || filter !== 'all' ? MAX_PER_GROUP.scoped : MAX_PER_GROUP.all

    if (tokens.length === 0) {
      const pool = all.filter(inFilter)
      if (scope || filter !== 'all') {
        for (const group of GROUP_ORDER) {
          const items = pool.filter((i) => i.group === group).slice(0, cap)
          if (items.length) sections.push({ group, items })
        }
        return sections
      }
      const recent = [...memory.values()]
        .sort((a, b) => frecency(b, now) - frecency(a, now))
        .map((v) => byKey.get(v.key))
        .filter((i): i is Item => !!i && !i.forget)
        .slice(0, 6)
      const seen = new Set(recent.map((i) => i.key))
      if (recent.length) sections.push({ group: 'recent', items: recent })
      const openTabs = tabItems.filter((i) => !seen.has(i.key)).slice(0, 6)
      if (openTabs.length) sections.push({ group: 'tabs', items: openTabs })
      const conns = objects.filter((i) => i.group === 'connections' && !seen.has(i.key)).slice(0, 6)
      if (conns.length) sections.push({ group: 'connections', items: conns })
      sections.push({ group: 'commands', items: commands.filter((i) => !seen.has(i.key)).slice(0, 6) })
      return sections
    }

    const scored = all
      .filter(inFilter)
      .map((item) => {
        const score = scoreOf(tokens, item.searchable)
        return { item, score: score > 0 ? score + item.weight + frecency(memory.get(item.key), now) : 0 }
      })
      .filter((s) => s.score > 0)
      .sort((a, b) => b.score - a.score)
    const best = scored[0]
    const runnerUp = scored[1]
    const topped = !scope && filter === 'all' && best && (!runnerUp || best.score - runnerUp.score >= 6)
    if (topped) sections.push({ group: 'top', items: [best.item] })
    const rest = topped ? scored.slice(1) : scored
    for (const group of GROUP_ORDER) {
      const members = rest.filter((s) => s.item.group === group).map((s) => s.item)
      if (!members.length) continue
      const items = members.slice(0, cap)
      const more = members.length - items.length
      const whole = FILTER_OF[group]
      if (more > 0 && whole && whole !== filter) {
        items.push({
          key: `more:${group}`,
          group: 'more',
          title: t('cmd.more', { count: more }),
          icon: <Search className="h-4 w-4" />,
          searchable: prepare({ title: '' }),
          weight: 0,
          run: () => { setFilter(whole); setActiveKey(null) },
        })
      }
      sections.push({ group, items })
    }
    return sections
  }, [tokens, all, inFilter, scope, filter, byKey, tabItems, objects, commands, t])

  const flat = useMemo(() => layout.flatMap((s) => s.items), [layout])
  const activeIndex = Math.max(0, activeKey === null ? 0 : flat.findIndex((i) => i.key === activeKey))
  const active = flat[activeIndex]

  useEffect(() => {
    list.current?.querySelector('[data-active="true"]')?.scrollIntoView({ block: 'nearest' })
  }, [activeIndex, layout])

  // ── Acts ─────────────────────────────────────────────────────────────────

  const choose = (item: Item) => {
    if (item.key.startsWith('more:')) {
      item.run()
      input.current?.focus()
      return
    }
    if (!item.forget) remember({ key: item.key, title: item.title, subtitle: item.subtitle ?? null, kind: item.group })
    ran.current = true
    onClose()
    // Once the palette has let go of the focus: a dialog the action opens must get it.
    window.setTimeout(item.run, 0)
  }

  const enter = (next: Scope) => {
    setScope(next)
    setQuery('')
    setActiveKey(null)
  }

  const type = (value: string) => {
    const prefix = PREFIXES[value.charAt(0)]
    if (prefix && value.length === 1 && filter === 'all' && !scope) {
      setFilter(prefix)
      setQuery('')
    } else {
      setQuery(value)
    }
    setActiveKey(null)
  }

  const back = (): boolean => {
    if (scope) { setScope(null); setActiveKey(null); return true }
    if (filter !== 'all') { setFilter('all'); setActiveKey(null); return true }
    return false
  }

  const onKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    const move = (to: number) => {
      e.preventDefault()
      if (!flat.length) return
      setActiveKey(flat[(to + flat.length) % flat.length]?.key ?? null)
    }
    switch (e.key) {
      case 'ArrowDown': return move(activeIndex + 1)
      case 'ArrowUp': return move(activeIndex - 1)
      case 'PageDown': return move(Math.min(flat.length - 1, activeIndex + 8))
      case 'PageUp': return move(Math.max(0, activeIndex - 8))
      case 'Enter':
        e.preventDefault()
        if (!e.nativeEvent.isComposing && active) choose(active)
        return
      case 'Tab':
        e.preventDefault()
        if (active?.scope) enter(active.scope)
        return
      case 'Backspace':
        if (query === '' && back()) e.preventDefault()
        return
    }
  }

  const placeholder = scope
    ? t('cmd.placeholderScope', { label: scope.label })
    : filter === 'objects' ? t('cmd.placeholderObjects')
    : filter === 'api' ? t('cmd.placeholderApi')
    : filter === 'commands' ? t('cmd.placeholderCommands')
    : t('cmd.placeholder')

  const nothing = flat.length === 0 && tokens.length > 0

  return (
    <DialogContent
      aria-describedby={undefined}
      className="top-[12vh] flex max-h-[76vh] w-[calc(100%-2rem)] max-w-3xl translate-y-0 flex-col gap-0 overflow-hidden border-border-subtle bg-card p-0 data-[state=closed]:slide-out-to-top-[10vh] data-[state=open]:slide-in-from-top-[10vh] [&>button:last-child]:hidden"
      onOpenAutoFocus={(e) => { e.preventDefault(); input.current?.focus() }}
      onCloseAutoFocus={(e) => { if (ran.current) e.preventDefault() }}
      onEscapeKeyDown={(e) => { if (back()) e.preventDefault() }}
    >
      <DialogTitle className="sr-only">{t('cmd.searchEverywhere')}</DialogTitle>

      <div className="flex items-center gap-2 border-b border-border-subtle px-3">
        <Search className="h-4 w-4 shrink-0 text-muted-foreground" />
        {scope && (
          <button
            type="button"
            onClick={() => { setScope(null); input.current?.focus() }}
            className="flex max-w-56 shrink-0 items-center gap-1 rounded-md bg-primary/10 px-1.5 py-0.5 text-xs font-medium text-primary hover:bg-primary/15"
            aria-label={t('cmd.leaveScope', { label: scope.label })}
          >
            {scope.kind === 'table' ? <Table2 className="h-3 w-3 shrink-0" /> : scope.kind === 'collection' ? <Globe className="h-3 w-3 shrink-0" /> : <Database className="h-3 w-3 shrink-0" />}
            <span className="truncate">{scope.label}</span>
            <X className="h-3 w-3 shrink-0 opacity-70" />
          </button>
        )}
        <input
          ref={input}
          role="combobox"
          aria-expanded
          aria-autocomplete="list"
          aria-controls={listId}
          aria-activedescendant={active ? `${listId}-${activeIndex}` : undefined}
          value={query}
          placeholder={placeholder}
          onChange={(e) => type(e.target.value)}
          onKeyDown={onKeyDown}
          spellCheck={false}
          autoComplete="off"
          className="h-12 min-w-0 flex-1 bg-transparent text-[0.95rem] outline-none placeholder:text-muted-foreground"
        />
        {warming && (
          <span className="flex shrink-0 items-center gap-1.5 text-[11px] text-muted-foreground">
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
            <span className="hidden sm:inline">{t('cmd.searching')}</span>
          </span>
        )}
        <Kbd className="hidden sm:inline-flex">{t('cmd.escape')}</Kbd>
      </div>

      <div className="flex shrink-0 items-center gap-1 overflow-x-auto border-b border-border-subtle px-2 py-1.5">
        {FILTERS.map((f) => (
          <button
            key={f.id}
            type="button"
            onClick={() => { setFilter(f.id); setScope(null); setActiveKey(null); input.current?.focus() }}
            className={cn(
              'flex shrink-0 items-center gap-1.5 rounded-md px-2 py-1 text-xs transition-colors',
              filter === f.id && !scope ? 'bg-accent font-medium text-foreground' : 'text-muted-foreground hover:bg-accent/60 hover:text-foreground',
            )}
          >
            {t(f.label)}
            {f.prefix && <Kbd className="h-4 min-w-4 text-[0.6rem]">{f.prefix}</Kbd>}
          </button>
        ))}
      </div>

      <div className="flex min-h-0 flex-1">
        <div ref={list} id={listId} role="listbox" className="min-h-0 min-w-0 flex-1 overflow-y-auto p-1.5">
          {layout.map((s) => (
            <div key={s.group} className="mb-1" role="presentation">
              <p className="px-2.5 pb-1 pt-2 text-[0.7rem] font-medium uppercase tracking-wide text-muted-foreground">{t(GROUP_TITLES[s.group])}</p>
              {s.items.map((item) => {
                const at = flat.indexOf(item)
                return (
                  <Row
                    key={item.key}
                    id={`${listId}-${at}`}
                    item={item}
                    tokens={tokens}
                    active={at === activeIndex}
                    insideLabel={t('cmd.searchInside')}
                    onHover={() => { if (at !== activeIndex) setActiveKey(item.key) }}
                    onChoose={() => choose(item)}
                  />
                )
              })}
            </div>
          ))}
          {nothing && (
            <div className="px-4 py-10 text-center text-sm text-muted-foreground">
              {warming ? t('cmd.searching') : t('cmd.noMatch', { query: deferred })}
            </div>
          )}
        </div>
        {active?.detail && <Preview detail={active.detail} columnsLabel={t('cmd.group.columns')} />}
      </div>

      <div className="flex shrink-0 items-center gap-3 border-t border-border-subtle bg-muted/30 px-3 py-1.5 text-[0.7rem] text-muted-foreground">
        <span className="flex items-center gap-1"><Kbd>↑</Kbd><Kbd>↓</Kbd>{t('cmd.browse')}</span>
        <span className="flex items-center gap-1"><Kbd>↵</Kbd>{t('cmd.open')}</span>
        {active?.scope && <span className="flex items-center gap-1"><Kbd>Tab</Kbd>{t('cmd.searchInside')}</span>}
        {(scope || filter !== 'all') && <span className="hidden items-center gap-1 sm:flex"><Kbd>⌫</Kbd>{t('cmd.back')}</span>}
      </div>
    </DialogContent>
  )
}

// ── The catalog as results ──────────────────────────────────────────────────

/** Connections, databases, tables, saved queries and API requests, ready to be searched. */
function buildObjects(catalog: DeepCatalog, activeConnectionId: string | null): Item[] {
  const out: Item[] = []
  const byId = new Map(catalog.connections.map((c) => [c.id, c]))
  const near = (id: string | null | undefined) => (id && id === activeConnectionId ? 6 : 0)
  const folderNames = new Map(catalog.folders.map((f) => [f.id, f.name]))

  for (const conn of catalog.connections) {
    const api = conn.driver === 'http'
    const folder = folderNames.get(catalog.folderOf[conn.id] ?? '')
    const host = conn.driver === 'sqlite' ? conn.filePath : conn.host
    const subtitle = [conn.environment && `[${conn.environment}]`, api ? conn.host : conn.database ? `${conn.database}@${host ?? ''}` : host, folder].filter(Boolean).join(' \u00b7 ')
    const key = api ? `coll:${conn.id}` : `conn:${conn.id}`
    out.push({
      key,
      group: api ? 'api' : 'connections',
      title: conn.name,
      subtitle: subtitle || undefined,
      icon: <ConnectionGlyph conn={conn} className="flex scale-[0.8] items-center" />,
      searchable: prepare({ title: conn.name, name: conn.database ?? '', keywords: [conn.driver, conn.environment, host].filter(Boolean).join(' '), context: folder ?? '' }),
      weight: 6 + near(conn.id),
      scope: { key, label: conn.name, kind: api ? 'collection' : 'connection' },
      detail: { kind: 'text', text: [conn.name, subtitle].filter(Boolean).join('\n') },
      run: () => {
        if (!api) useEditorStore.getState().setActiveConnection(conn.id)
        revealInExplorer([`c:${conn.id}`])
      },
    })
  }

  for (const [connId, databases] of catalog.databases) {
    const conn = byId.get(connId)
    if (!conn || !hasDatabaseLevel(conn)) continue
    for (const db of databases) {
      const key = `db:${connId}${SEP}${db}`
      out.push({
        key,
        group: 'databases',
        title: db,
        subtitle: conn.name,
        icon: <Database className="h-4 w-4" />,
        searchable: prepare({ title: db, context: conn.name }),
        weight: 2 + near(connId),
        within: [`conn:${connId}`],
        scope: { key, label: `${conn.name} \u203a ${db}`, kind: 'database' },
        run: () => {
          useEditorStore.getState().setActiveConnection(conn.id, db)
          revealInExplorer([`c:${conn.id}`, `d:${conn.id}${SEP}${db}`])
        },
      })
    }
  }

  for (const { conn, database, schema } of catalog.schemas) {
    const target = { connectionId: conn.id, database }
    const where = [conn.name, database].filter(Boolean).join(' \u203a ')
    const within = [`conn:${conn.id}`, ...(database ? [`db:${conn.id}${SEP}${database}`] : [])]
    const reveal = [`c:${conn.id}`, ...(database && hasDatabaseLevel(conn) ? [`d:${conn.id}${SEP}${database}`] : [])]
    for (const table of schema.tables) {
      const key = `table:${conn.id}${SEP}${database ?? ''}${SEP}${table.name}`
      const short = table.schema && table.name.startsWith(`${table.schema}.`) ? table.name.slice(table.schema.length + 1) : table.name
      out.push({
        key,
        group: 'tables',
        title: short,
        subtitle: [where, table.schema].filter(Boolean).join(' \u203a '),
        icon: table.type === 'view' ? <Eye className="h-4 w-4" /> : table.type === 'materialized_view' ? <Layers className="h-4 w-4" /> : <Table2 className="h-4 w-4" />,
        searchable: prepare({ title: short, name: table.name, keywords: table.comment ?? '', context: `${where} ${table.schema ?? ''}` }),
        weight: 5 + near(conn.id),
        within,
        scope: { key, label: short, kind: 'table' },
        detail: { kind: 'table', table },
        run: () => {
          void useEditorStore.getState().openTable(table.name, target)
          revealInExplorer(reveal)
        },
      })
    }
    for (const fn of schema.functions ?? []) {
      out.push({
        key: `fn:${conn.id}${SEP}${database ?? ''}${SEP}${fn.name}${SEP}${fn.arguments}`,
        group: 'tables',
        title: fn.name,
        subtitle: [where, fn.schema, fn.kind].filter(Boolean).join(' \u203a '),
        icon: <Braces className="h-4 w-4" />,
        searchable: prepare({ title: fn.name, keywords: fn.kind, context: where }),
        weight: 3 + near(conn.id),
        within,
        detail: { kind: 'code', text: `${fn.name}(${fn.arguments})${fn.return_type ? ` \u2192 ${fn.return_type}` : ''}` },
        run: () => {
          connectionsApi.getFunction(conn.id, fn.name, database)
            .then((res) => useEditorStore.getState().openFunction(res.function.name, res.function.source ?? '', res.function.params ?? [], target))
            .catch((err: unknown) => toast.error(err instanceof Error ? err.message : String(err)))
        },
      })
    }
  }

  for (const q of catalog.savedQueries) {
    const conn = q.connectionId ? byId.get(q.connectionId) : undefined
    const where = [conn?.name, q.database, q.folder].filter(Boolean).join(' \u203a ')
    out.push({
      key: `query:${q.id}`,
      group: 'queries',
      title: q.name,
      subtitle: where || undefined,
      icon: <FileCode2 className="h-4 w-4" />,
      searchable: prepare({ title: q.name, keywords: q.description ?? '', context: where }),
      weight: 4 + near(q.connectionId),
      within: conn ? [`conn:${conn.id}`, ...(q.database ? [`db:${conn.id}${SEP}${q.database}`] : [])] : [],
      detail: { kind: 'code', text: q.sql.slice(0, 1200) },
      run: () => useEditorStore.getState().openQuery(q.sql, q.name, q.id, q.collaborative || false, conn ? { connectionId: conn.id, database: q.database ?? null } : undefined),
    })
  }

  for (const [collId, detail] of catalog.collections) {
    const coll = byId.get(collId)
    if (!coll) continue
    const folders = new Map(detail.folders.map((f) => [f.id, f]))
    const path = (folderId: string | null) => {
      const names: string[] = []
      const ids: string[] = []
      for (let f = folderId ? folders.get(folderId) : undefined; f; f = f.parentId ? folders.get(f.parentId) : undefined) {
        names.unshift(f.name)
        ids.unshift(f.id)
      }
      return { names, ids }
    }
    for (const f of detail.folders) {
      const p = path(f.id)
      out.push({
        key: `afolder:${f.id}`,
        group: 'api',
        title: f.name,
        subtitle: [coll.name, ...p.names.slice(0, -1)].join(' \u203a '),
        icon: <Folder className="h-4 w-4" />,
        searchable: prepare({ title: f.name, context: [coll.name, ...p.names].join(' ') }),
        weight: 1,
        within: [`coll:${collId}`],
        run: () => revealInExplorer([`c:${collId}`, ...p.ids.map((id) => `af:${id}`)]),
      })
    }
    for (const r of detail.requests) {
      const p = path(r.folderId)
      const method = r.spec?.method ?? r.method
      const url = r.spec?.url ?? r.url
      out.push({
        key: `req:${r.id}`,
        group: 'api',
        title: r.name,
        subtitle: [coll.name, ...p.names].join(' \u203a '),
        icon: <MethodBadge method={method} className="w-auto text-[8px]" />,
        searchable: prepare({ title: r.name, name: url, keywords: method, context: [coll.name, ...p.names].join(' ') }),
        weight: 4,
        within: [`coll:${collId}`],
        detail: { kind: 'code', text: `${method} ${url}` },
        run: () => {
          openRequest(collId, r)
          revealInExplorer([`c:${collId}`, ...p.ids.map((id) => `af:${id}`)])
        },
      })
    }
  }
  return out
}

// ── Drawing ──────────────────────────────────────────────────────────────────

function Kbd({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <kbd className={cn('inline-flex h-5 min-w-5 items-center justify-center rounded border border-border-subtle bg-muted/60 px-1 font-mono text-[0.65rem] text-muted-foreground', className)}>
      {children}
    </kbd>
  )
}

function Lit({ text, tokens }: { text: string; tokens: readonly string[] }) {
  const lit = useMemo(() => highlights(text, tokens), [text, tokens])
  return (
    <>
      {runsOf(text, lit).map((run, i) => run.lit
        ? <mark key={i} className="rounded-[2px] bg-primary/20 text-inherit">{run.text}</mark>
        : <span key={i}>{run.text}</span>)}
    </>
  )
}

function Row({ id, item, tokens, active, insideLabel, onHover, onChoose }: {
  id: string
  item: Item
  tokens: readonly string[]
  active: boolean
  insideLabel: string
  onHover: () => void
  onChoose: () => void
}) {
  const more = item.key.startsWith('more:')
  return (
    <div
      id={id}
      role="option"
      aria-selected={active}
      data-active={active}
      // Keeps the caret in the search box.
      onMouseDown={(e) => e.preventDefault()}
      // `mousemove`, not `mouseenter`: the arrow keys scroll the list under a still pointer.
      onMouseMove={onHover}
      onClick={onChoose}
      className={cn(
        'flex cursor-pointer select-none items-center gap-3 rounded-lg px-2.5 py-1.5 text-sm',
        active ? 'bg-accent text-accent-foreground' : 'text-foreground',
        more && 'text-muted-foreground',
      )}
    >
      <span className={cn('flex h-7 w-7 shrink-0 items-center justify-center rounded-md border border-border-subtle bg-background text-muted-foreground', active && 'text-foreground')}>
        {item.icon}
      </span>
      <div className="min-w-0 flex-1">
        <div className="truncate">{more ? item.title : <Lit text={item.title} tokens={tokens} />}</div>
        {item.subtitle && <div className="truncate text-xs text-muted-foreground">{item.subtitle}</div>}
      </div>
      {item.shortcut && <Kbd className="shrink-0">{item.shortcut}</Kbd>}
      {active && item.scope && (
        <span className="hidden shrink-0 items-center gap-1 text-[0.7rem] text-muted-foreground sm:flex"><Kbd>Tab</Kbd>{insideLabel}</span>
      )}
    </div>
  )
}

function Preview({ detail, columnsLabel }: { detail: Detail; columnsLabel: string }) {
  return (
    <div className="hidden w-64 shrink-0 overflow-y-auto border-l border-border-subtle p-3 text-xs md:block">
      {detail.kind === 'table' ? (
        <>
          <p className="mb-1 truncate font-medium text-foreground">{detail.table.name}</p>
          {detail.table.comment && <p className="mb-2 text-muted-foreground">{detail.table.comment}</p>}
          <p className="mb-1 text-[0.65rem] font-medium uppercase tracking-wide text-muted-foreground">{columnsLabel} · {detail.table.columns.length}</p>
          <ul className="space-y-0.5">
            {detail.table.columns.slice(0, 40).map((c) => (
              <li key={c.name} className="flex items-baseline justify-between gap-2">
                <span className={cn('truncate font-mono', c.primaryKey ? 'text-primary' : 'text-foreground')}>{c.name}</span>
                <span className="shrink-0 truncate font-mono text-[0.65rem] text-muted-foreground">{c.dataType}</span>
              </li>
            ))}
            {detail.table.columns.length > 40 && <li className="text-muted-foreground">…</li>}
          </ul>
        </>
      ) : detail.kind === 'code' ? (
        <pre className="whitespace-pre-wrap break-all font-mono text-[0.7rem] text-foreground">{detail.text}</pre>
      ) : (
        <p className="whitespace-pre-wrap text-muted-foreground">{detail.text}</p>
      )}
    </div>
  )
}
