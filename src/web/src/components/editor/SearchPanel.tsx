import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type CSSProperties, type KeyboardEvent, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { EditorView, keymap, type Panel } from '@codemirror/view'
import { Prec, StateEffect, StateField, type Extension } from '@codemirror/state'
import {
  search, SearchQuery, getSearchQuery, setSearchQuery, openSearchPanel, closeSearchPanel,
  findNext, findPrevious, replaceNext, replaceAll,
} from '@codemirror/search'
import { ArrowDown, ArrowUp, CaseSensitive, ChevronRight, Regex, Replace, ReplaceAll, WholeWord, X, type LucideIcon } from 'lucide-react'
import { Tip } from '@/components/ui/tooltip'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'

const MAX_COUNT = 1000

// The SQL editor is always dark, whatever the app theme: its widget keeps the dark tokens.
const DARK_TOKENS = {
  '--color-background': '#121314',
  '--color-popover': '#1C1C1F',
  '--color-popover-foreground': '#FAFAFA',
  '--color-border': '#27272A',
  '--color-input': '#3F3F46',
  '--color-muted-foreground': '#A1A1AA',
  '--color-accent': '#27272A',
  '--color-accent-foreground': '#FAFAFA',
} as CSSProperties

const setReplaceOpen = StateEffect.define<boolean>()
const replaceOpenField = StateField.define<boolean>({
  create: () => false,
  update(value, tr) {
    for (const e of tr.effects) if (e.is(setReplaceOpen)) value = e.value
    return value
  },
})

type Host = { dom: HTMLElement; view: EditorView }
const listeners = new WeakMap<EditorView, Set<() => void>>()

function open(replace: boolean) {
  return (view: EditorView) => {
    view.dispatch({ effects: setReplaceOpen.of(replace && !view.state.readOnly) })
    openSearchPanel(view)
    return true
  }
}

function searchPanelExtension(onHost: (host: Host | null) => void): Extension {
  return [
    replaceOpenField,
    search({
      top: true,
      createPanel: (view): Panel => {
        const dom = document.createElement('div')
        dom.className = 'cm-dblumi-search'
        return {
          dom,
          top: true,
          mount: () => onHost({ dom, view }),
          update: () => listeners.get(view)?.forEach((l) => l()),
          destroy: () => onHost(null),
        }
      },
    }),
    // Ctrl+R / Ctrl+H would reload the page / open the history: they open the replace row instead.
    Prec.high(keymap.of([
      { key: 'Mod-f', run: open(false) },
      { key: 'Mod-r', run: open(true) },
      { key: 'Mod-h', run: open(true) },
    ])),
    EditorView.theme({
      // A floating widget at the top right, over the text, instead of a full-width bar.
      '.cm-panels.cm-panels-top': {
        position: 'absolute',
        top: '0',
        marginTop: '6px',
        right: '16px',
        left: 'auto',
        maxWidth: 'calc(100% - 24px)',
        border: 'none !important',
        backgroundColor: 'transparent !important',
        zIndex: '30',
      },
    }),
  ]
}

/** The search / replace widget of a CodeMirror editor: add `extension` to the editor, render `portal`. */
export function useSearchPanel({ dark = false }: { dark?: boolean } = {}) {
  const [host, setHost] = useState<Host | null>(null)
  const extension = useMemo(() => searchPanelExtension(setHost), [])
  const portal = host ? createPortal(<SearchWidget view={host.view} dark={dark} />, host.dom) : null
  return { extension, portal }
}

type QueryPatch = Partial<Pick<SearchQuery, 'search' | 'caseSensitive' | 'regexp' | 'wholeWord' | 'replace'>>

function SearchWidget({ view, dark }: { view: EditorView; dark: boolean }) {
  const { t } = useI18n()
  const subscribe = useCallback((l: () => void) => {
    let set = listeners.get(view)
    if (!set) listeners.set(view, (set = new Set()))
    set.add(l)
    return () => { set.delete(l) }
  }, [view])
  const state = useSyncExternalStore(subscribe, () => view.state)
  const query = getSearchQuery(state)
  const readOnly = state.readOnly
  const replaceOpen = !readOnly && state.field(replaceOpenField, false) === true
  const findRef = useRef<HTMLInputElement>(null)
  const replaceRef = useRef<HTMLInputElement>(null)

  useEffect(() => {
    findRef.current?.focus()
    findRef.current?.select()
  }, [])

  const { doc, selection } = state
  const count = useMemo(() => {
    if (!query.search || !query.valid) return { total: 0, current: 0 }
    const main = selection.main
    const cursor = query.getCursor(doc)
    let total = 0
    let current = 0
    for (let m = cursor.next(); !m.done; m = cursor.next()) {
      total++
      if (m.value.from === main.from && m.value.to === main.to) current = total
      if (total >= MAX_COUNT) break
    }
    return { total, current }
  }, [doc, selection, query])

  const setQuery = (patch: QueryPatch) => {
    const next = new SearchQuery({
      search: query.search,
      caseSensitive: query.caseSensitive,
      regexp: query.regexp,
      wholeWord: query.wholeWord,
      literal: query.literal,
      replace: query.replace,
      ...patch,
    })
    view.dispatch({ effects: setSearchQuery.of(next) })
    if (patch.replace !== undefined || !next.search || !next.valid) return
    // As you type, the first match from the cursor is selected and shown.
    const from = view.state.selection.main.from
    let m = next.getCursor(view.state, from).next()
    if (m.done) m = next.getCursor(view.state).next()
    if (!m.done) {
      view.dispatch({ selection: { anchor: m.value.from, head: m.value.to }, effects: EditorView.scrollIntoView(m.value.from, { y: 'center' }) })
    }
  }

  const showReplace = (on: boolean) => {
    view.dispatch({ effects: setReplaceOpen.of(on) })
    if (on) requestAnimationFrame(() => replaceRef.current?.focus())
    else findRef.current?.focus()
  }

  const close = () => {
    closeSearchPanel(view)
    view.focus()
  }

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const mod = e.ctrlKey || e.metaKey
    const key = e.key.toLowerCase()
    let handled = true
    if (e.key === 'Escape') close()
    else if (mod && key === 'f') { showReplace(false); findRef.current?.select() }
    else if (mod && (key === 'r' || key === 'h')) { if (!readOnly) showReplace(true) }
    else if (mod && e.altKey && e.key === 'Enter') { if (!readOnly) replaceAll(view) }
    else if (e.key === 'F3') (e.shiftKey ? findPrevious : findNext)(view)
    else if (e.altKey && !mod && key === 'c') setQuery({ caseSensitive: !query.caseSensitive })
    else if (e.altKey && !mod && key === 'w') setQuery({ wholeWord: !query.wholeWord })
    else if (e.altKey && !mod && key === 'r') setQuery({ regexp: !query.regexp })
    else handled = false
    if (handled) { e.preventDefault(); e.stopPropagation() }
  }

  const status = !query.search
    ? ''
    : !query.valid || count.total === 0
      ? t('search.noResults')
      : t('search.position', { i: count.current || '?', n: count.total >= MAX_COUNT ? `${MAX_COUNT}+` : count.total })

  return (
    <div
      className="flex items-start gap-0.5 rounded-md border border-border bg-popover p-1 font-sans text-popover-foreground shadow-lg"
      style={dark ? DARK_TOKENS : undefined}
      onKeyDown={onKeyDown}
    >
      {!readOnly && (
        <IconButton
          icon={ChevronRight}
          label={t('search.toggleReplace')}
          onClick={() => showReplace(!replaceOpen)}
          iconClassName={cn('transition-transform', replaceOpen && 'rotate-90')}
          className="h-auto self-stretch"
        />
      )}
      <div className="flex min-w-0 flex-col gap-1">
        <div className="flex items-center gap-0.5">
          <Field invalid={!!query.search && !query.valid}>
            <input
              ref={findRef}
              main-field="true"
              value={query.search}
              placeholder={t('search.find')}
              aria-label={t('search.find')}
              spellCheck={false}
              onChange={(e) => setQuery({ search: e.target.value })}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && !e.altKey && !e.ctrlKey && !e.metaKey) {
                  e.preventDefault()
                  ;(e.shiftKey ? findPrevious : findNext)(view)
                }
              }}
              className="min-w-0 flex-1 bg-transparent text-xs outline-none placeholder:text-muted-foreground"
            />
            <Toggle icon={CaseSensitive} label={t('search.matchCase')} on={query.caseSensitive} onClick={() => setQuery({ caseSensitive: !query.caseSensitive })} />
            <Toggle icon={WholeWord} label={t('search.wholeWord')} on={query.wholeWord} onClick={() => setQuery({ wholeWord: !query.wholeWord })} />
            <Toggle icon={Regex} label={t('search.regexp')} on={query.regexp} onClick={() => setQuery({ regexp: !query.regexp })} />
          </Field>
          <span
            className={cn(
              'w-[88px] shrink-0 truncate px-1.5 text-[11px] tabular-nums text-muted-foreground',
              status && count.total === 0 && 'text-destructive',
            )}
          >
            {status}
          </span>
          <IconButton icon={ArrowUp} label={t('search.previous')} onClick={() => findPrevious(view)} disabled={count.total === 0} />
          <IconButton icon={ArrowDown} label={t('search.next')} onClick={() => findNext(view)} disabled={count.total === 0} />
          <IconButton icon={X} label={t('search.close')} onClick={close} />
        </div>
        {replaceOpen && (
          <div className="flex items-center gap-0.5">
            <Field>
              <input
                ref={replaceRef}
                value={query.replace}
                placeholder={t('search.replace')}
                aria-label={t('search.replace')}
                spellCheck={false}
                onChange={(e) => setQuery({ replace: e.target.value })}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' && !e.altKey && !e.ctrlKey && !e.metaKey) {
                    e.preventDefault()
                    replaceNext(view)
                  }
                }}
                className="min-w-0 flex-1 bg-transparent text-xs outline-none placeholder:text-muted-foreground"
              />
            </Field>
            <IconButton icon={Replace} label={t('search.replaceOne')} onClick={() => replaceNext(view)} disabled={count.total === 0} />
            <IconButton icon={ReplaceAll} label={t('search.replaceAll')} onClick={() => replaceAll(view)} disabled={count.total === 0} />
          </div>
        )}
      </div>
    </div>
  )
}

function Field({ invalid = false, children }: { invalid?: boolean; children: ReactNode }) {
  return (
    <div
      className={cn(
        'flex h-7 w-52 min-w-0 items-center gap-0.5 rounded border border-input bg-background pl-2 pr-0.5 focus-within:border-primary focus-within:ring-1 focus-within:ring-primary/40',
        invalid && 'border-destructive focus-within:border-destructive focus-within:ring-destructive/40',
      )}
    >
      {children}
    </div>
  )
}

function Toggle({ icon: Icon, label, on, onClick }: { icon: LucideIcon; label: string; on: boolean; onClick: () => void }) {
  return (
    <Tip label={label}>
      <button
        type="button"
        aria-label={label}
        aria-pressed={on}
        onMouseDown={(e) => e.preventDefault()}
        onClick={onClick}
        className={cn(
          'flex size-5 shrink-0 items-center justify-center rounded-sm text-muted-foreground hover:bg-accent hover:text-accent-foreground',
          on && 'bg-primary/15 text-primary ring-1 ring-primary/50 hover:bg-primary/20 hover:text-primary',
        )}
      >
        <Icon className="size-3.5" />
      </button>
    </Tip>
  )
}

function IconButton({ icon: Icon, label, onClick, disabled = false, className, iconClassName }: {
  icon: LucideIcon
  label: string
  onClick: () => void
  disabled?: boolean
  className?: string
  iconClassName?: string
}) {
  return (
    <Tip label={label}>
      <button
        type="button"
        aria-label={label}
        disabled={disabled}
        onClick={onClick}
        className={cn(
          'flex size-6 shrink-0 items-center justify-center rounded-sm text-muted-foreground hover:bg-accent hover:text-accent-foreground disabled:pointer-events-none disabled:opacity-40',
          className,
        )}
      >
        <Icon className={cn('size-3.5', iconClassName)} />
      </button>
    </Tip>
  )
}
