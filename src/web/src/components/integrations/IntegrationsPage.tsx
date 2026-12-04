import { useLayoutEffect, useMemo, useRef, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { AlertTriangle, BookOpen, Loader2, Webhook, X } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Tip } from '@/components/ui/tooltip'
import { useI18n } from '@/i18n'
import { EndpointDetail } from './endpoint'
import { GettingStarted } from './getting-started'
import { selectIntegrations, selectionKey, useIntegrationsStore } from './integrations.store'
import { tagLabel } from './labels'
import { McpOverview, McpToolDetail } from './mcp'
import { MCP_TOOLS } from './mcp-tools'
import { IntegrationsNav } from './nav'
import { type OpenApiDoc, endpointsOf, filterGroups, fold } from './openapi'
import { CreateTokenDialog, TokensSection } from './tokens'

async function fetchSpec(): Promise<OpenApiDoc> {
  const res = await fetch('/api/docs/openapi.json', { credentials: 'include' })
  if (!res.ok) throw new Error(`HTTP ${res.status}`)
  return (await res.json()) as OpenApiDoc
}

/**
 * « API & MCP »: integration tokens, then the documentation of the REST API (read from the
 * server's OpenAPI document) and of the MCP server, with samples using this instance's URL.
 */
export function IntegrationsPage({ onClose }: { onClose: () => void }) {
  const { t, locale } = useI18n()
  const origin = window.location.origin
  const selection = useIntegrationsStore((s) => s.selection)
  const [search, setSearch] = useState('')
  const spec = useQuery({ queryKey: ['openapi-doc'], queryFn: fetchSpec, staleTime: Infinity, retry: 1 })
  const groups = useMemo(() => (spec.data ? endpointsOf(spec.data) : []), [spec.data])
  const shown = useMemo(() => filterGroups(groups, search, (tag) => tagLabel(t, tag)), [groups, search, t])
  const tools = useMemo(() => {
    const q = fold(search.trim())
    return q ? MCP_TOOLS.filter((tool) => fold(`${tool.name} ${tool.title[locale]} ${tool.description[locale]}`).includes(q)) : MCP_TOOLS
  }, [search, locale])

  const main = useRef<HTMLDivElement>(null)
  const key = selectionKey(selection)
  useLayoutEffect(() => {
    main.current?.scrollTo({ top: 0 })
  }, [key])

  let content: React.ReactNode
  if (selection.kind === 'tokens') content = <TokensSection />
  else if (selection.kind === 'start') content = <GettingStarted origin={origin} />
  else if (selection.kind === 'mcp') content = <McpOverview origin={origin} />
  else if (selection.kind === 'mcp-tool') {
    const tool = MCP_TOOLS.find((x) => x.name === selection.name)
    content = tool ? <McpToolDetail tool={tool} origin={origin} /> : <McpOverview origin={origin} />
  } else {
    const endpoint = groups.flatMap((g) => g.endpoints).find((e) => e.id === selection.id)
    content =
      endpoint && spec.data ? (
        <EndpointDetail endpoint={endpoint} doc={spec.data} origin={origin} />
      ) : spec.isError ? (
        <div className="mx-auto mt-20 flex max-w-md flex-col items-center gap-3 px-6 text-center text-[13px] text-text-secondary">
          <AlertTriangle className="size-6 text-warning" />
          <p>{t('integrations.specFailed')}</p>
          <Button size="sm" variant="outline" onClick={() => void spec.refetch()}>
            {t('common.retry')}
          </Button>
        </div>
      ) : (
        <div className="flex justify-center py-20">
          <Loader2 className="size-5 animate-spin text-text-muted" />
        </div>
      )
  }

  return (
    <div className="flex h-full flex-col overflow-hidden bg-background">
      <div className="flex h-12 flex-shrink-0 items-center gap-3 border-b border-border-subtle bg-surface px-6">
        <Webhook className="size-4 text-primary" />
        <h1 className="text-sm font-semibold">{t('integrations.title')}</h1>
        <span className="hidden truncate text-xs text-text-muted md:inline">{t('integrations.subtitle')}</span>
        <span className="flex-1" />
        {spec.data && (
          <span className="hidden font-mono text-[11px] text-text-muted sm:inline">
            {spec.data.info.title} v{spec.data.info.version}
          </span>
        )}
        <Button size="sm" variant="ghost" className="h-7 gap-1.5 text-xs" asChild>
          <a href="/api/docs" target="_blank" rel="noreferrer">
            <BookOpen className="size-3.5" /> Swagger
          </a>
        </Button>
        <Tip label={t('common.close')}>
          <Button size="icon" variant="ghost" className="size-7" aria-label={t('common.close')} onClick={onClose}>
            <X className="size-4" />
          </Button>
        </Tip>
      </div>
      <div className="flex min-h-0 flex-1">
        <IntegrationsNav
          groups={shown}
          tools={tools}
          loading={spec.isLoading}
          failed={spec.isError}
          search={search}
          onSearch={setSearch}
          selection={selection}
          onSelect={selectIntegrations}
        />
        <main ref={main} className="min-w-0 flex-1 overflow-y-auto">
          {content}
        </main>
      </div>
      <CreateTokenDialog origin={origin} />
    </div>
  )
}
