import { useState, type ReactNode } from 'react'
import { BookOpen, ChevronRight, KeySquare, Plug, Search, Wrench, X } from 'lucide-react'
import { Input } from '@/components/ui/input'
import { Skeleton } from '@/components/ui/skeleton'
import { Tip } from '@/components/ui/tooltip'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { MethodChip } from './endpoint'
import { type IntegrationsSelection, selectionKey } from './integrations.store'
import { tagLabel } from './labels'
import type { McpTool } from './mcp-tools'
import type { EndpointGroup } from './openapi'

function Heading({ children }: { children: ReactNode }) {
  return <div className="mb-1 flex items-center gap-1.5 px-3 pt-5 text-[11px] font-semibold tracking-wider text-text-muted uppercase">{children}</div>
}

function NavRow({ active, onClick, children, tip }: { active: boolean; onClick: () => void; children: ReactNode; tip?: string }) {
  const row = (
    <button
      type="button"
      onClick={onClick}
      aria-current={active ? 'page' : undefined}
      className={cn(
        'relative flex w-full items-center gap-2 rounded-md px-3 py-1.5 text-left text-[13px] transition-colors',
        active ? 'bg-surface-overlay font-medium text-foreground' : 'text-text-secondary hover:bg-surface-raised hover:text-foreground',
      )}
    >
      {active && <span className="absolute inset-y-1.5 left-0 w-[3px] rounded-full bg-primary" />}
      {children}
    </button>
  )
  return tip ? (
    <Tip label={tip} side="right">
      {row}
    </Tip>
  ) : (
    row
  )
}

export function IntegrationsNav({
  groups,
  tools,
  loading,
  failed,
  search,
  onSearch,
  selection,
  onSelect,
}: {
  groups: readonly EndpointGroup[]
  tools: readonly McpTool[]
  loading: boolean
  failed: boolean
  search: string
  onSearch: (v: string) => void
  selection: IntegrationsSelection
  onSelect: (s: IntegrationsSelection) => void
}) {
  const { t, locale } = useI18n()
  const key = selectionKey(selection)
  const searching = search.trim() !== ''
  const [opened, setOpened] = useState<Set<string>>(new Set())
  const toggle = (tag: string) =>
    setOpened((prev) => {
      const next = new Set(prev)
      if (next.has(tag)) next.delete(tag)
      else next.add(tag)
      return next
    })
  const empty = searching && !groups.length && !tools.length
  return (
    <nav className="flex w-72 shrink-0 flex-col border-r border-border-subtle bg-surface">
      <div className="p-3">
        <div className="relative">
          <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-text-muted" />
          <Input
            value={search}
            onChange={(e) => onSearch(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape' && search) {
                e.stopPropagation()
                onSearch('')
              }
            }}
            placeholder={t('integrations.search')}
            aria-label={t('integrations.search')}
            className="h-8 pr-8 pl-8 text-[13px]"
          />
          {searching && (
            <button
              type="button"
              onClick={() => onSearch('')}
              aria-label={t('integrations.clearSearch')}
              className="absolute top-1/2 right-1.5 -translate-y-1/2 rounded p-1 text-text-muted hover:bg-surface-overlay hover:text-foreground"
            >
              <X className="size-3.5" />
            </button>
          )}
        </div>
      </div>
      <div className="flex-1 overflow-y-auto px-2 pb-6">
        {!searching && (
          <>
            <NavRow active={key === 'tokens'} onClick={() => onSelect({ kind: 'tokens' })}>
              <KeySquare className="size-4 shrink-0" /> {t('integrations.nav.tokens')}
            </NavRow>
            <NavRow active={key === 'start'} onClick={() => onSelect({ kind: 'start' })}>
              <BookOpen className="size-4 shrink-0" /> {t('integrations.nav.start')}
            </NavRow>
          </>
        )}

        {(!searching || groups.length > 0) && <Heading>{t('integrations.nav.rest')}</Heading>}
        {loading && !searching && (
          <div className="space-y-2 px-3 py-1">
            {Array.from({ length: 6 }, (_, i) => (
              <Skeleton key={i} className="h-4" style={{ width: `${55 + ((i * 17) % 40)}%` }} />
            ))}
          </div>
        )}
        {failed && !searching && <p className="px-3 py-1 text-xs text-text-muted">{t('integrations.specFailed')}</p>}
        {groups.map((g) => {
          const open = searching || opened.has(g.tag) || g.endpoints.some((e) => key === `ep:${e.id}`)
          return (
            <div key={g.tag}>
              <button
                type="button"
                onClick={() => toggle(g.tag)}
                disabled={searching}
                aria-expanded={open}
                className="flex w-full items-center gap-1.5 rounded-md px-3 py-1.5 text-left text-[13px] text-text-secondary transition-colors hover:bg-surface-raised hover:text-foreground disabled:pointer-events-none"
              >
                <ChevronRight className={cn('size-3.5 shrink-0 text-text-muted transition-transform', open && 'rotate-90')} />
                <span className="flex-1 truncate">{tagLabel(t, g.tag)}</span>
                <span className="text-[11px] text-text-muted tabular-nums">{g.endpoints.length}</span>
              </button>
              {open && (
                <div className="mb-1 ml-3 border-l border-border-subtle pl-1">
                  {g.endpoints.map((e) => (
                    <NavRow key={e.id} active={key === `ep:${e.id}`} onClick={() => onSelect({ kind: 'endpoint', id: e.id })} tip={`${e.method.toUpperCase()} ${e.path}`}>
                      <MethodChip method={e.method} className="w-12" />
                      <span className="truncate">{e.summary}</span>
                    </NavRow>
                  ))}
                </div>
              )}
            </div>
          )
        })}

        {(!searching || tools.length > 0) && <Heading>MCP</Heading>}
        {!searching && (
          <NavRow active={key === 'mcp'} onClick={() => onSelect({ kind: 'mcp' })}>
            <Plug className="size-4 shrink-0" /> {t('integrations.nav.mcp')}
          </NavRow>
        )}
        {tools.map((tool) => (
          <NavRow key={tool.name} active={key === `tool:${tool.name}`} onClick={() => onSelect({ kind: 'mcp-tool', name: tool.name })} tip={tool.title[locale]}>
            <Wrench className="size-3.5 shrink-0 text-text-muted" />
            <span className="truncate font-mono text-[12px]">{tool.name}</span>
          </NavRow>
        ))}

        {empty && <p className="px-4 py-10 text-center text-[13px] text-text-muted">{t('integrations.noMatch')}</p>}
      </div>
    </nav>
  )
}
