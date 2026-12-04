import { ArrowRight, Eye, History, KeySquare, Plug, ShieldCheck, Users, Wrench } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { useI18n } from '@/i18n'
import { Callout, CodeBlock, CodeTabs, CopyButton, DocColumns, DocHeader, InlineCode, Section, around } from './code'
import { selectIntegrations, setCreatingToken } from './integrations.store'
import { MCP_DEFAULT_LIMIT, MCP_MAX_LIMIT, MCP_TOOLS, type McpTool, mcpUrl } from './mcp-tools'
import { mcpClientSamples, mcpListSample, mcpToolSamples } from './snippets'

const METHODS = ['initialize', 'ping', 'tools/list', 'tools/call']

function Step({ n, title, children }: { n: number; title: string; children: React.ReactNode }) {
  return (
    <li className="flex gap-3">
      <span className="flex size-6 shrink-0 items-center justify-center rounded-full bg-primary/15 text-xs font-semibold text-primary">{n}</span>
      <div className="min-w-0 flex-1 space-y-2 pt-0.5">
        <div className="text-[13.5px] font-medium text-foreground">{title}</div>
        <div className="text-[13px] leading-relaxed text-text-secondary">{children}</div>
      </div>
    </li>
  )
}

/** What MCP is, how to plug an assistant into dblumi, and its tools. */
export function McpOverview({ origin }: { origin: string }) {
  const { t, locale } = useI18n()
  return (
    <DocColumns
      aside={
        <>
          <CodeTabs samples={mcpClientSamples(origin)} title={t('integrations.mcp.clients')} />
          <CodeBlock code={mcpListSample(origin).code} title={t('integrations.mcp.tryIt')} />
        </>
      }
    >
      <article className="space-y-8">
        <DocHeader eyebrow="MCP" title={t('integrations.mcp.title')}>
          <p className="text-[14px] leading-relaxed text-text-secondary">{t('integrations.mcp.lead')}</p>
        </DocHeader>

        <Section title={t('integrations.mcp.endpoint')}>
          <InlineCode value={mcpUrl(origin)} />
          <p className="text-[13px] leading-relaxed text-text-secondary">
            {t('integrations.mcp.transport')}{' '}
            {METHODS.map((m, i) => (
              <span key={m}>
                <code className="rounded bg-surface-overlay px-1 py-0.5 font-mono text-[11.5px] text-foreground">{m}</code>
                {i < METHODS.length - 1 ? ', ' : '.'}
              </span>
            ))}
          </p>
        </Section>

        <Section title={t('integrations.mcp.setup')}>
          <ol className="space-y-5">
            <Step n={1} title={t('integrations.mcp.step1')}>
              <p>{t('integrations.mcp.step1Text')}</p>
              <Button size="sm" variant="outline" className="mt-2" onClick={() => setCreatingToken(true)}>
                <KeySquare className="size-3.5" /> {t('tokens.new')}
              </Button>
            </Step>
            <Step n={2} title={t('integrations.mcp.step2')}>
              <p>{t('integrations.mcp.step2Text')}</p>
            </Step>
            <Step n={3} title={t('integrations.mcp.step3')}>
              <p>{t('integrations.mcp.step3Text')}</p>
            </Step>
          </ol>
        </Section>

        <Section title={t('integrations.mcp.rules')}>
          <div className="space-y-2">
            <Callout icon={<Eye />}>
              <p>{t('integrations.mcp.readOnly', { n: MCP_DEFAULT_LIMIT, max: MCP_MAX_LIMIT })}</p>
            </Callout>
            <Callout icon={<Users />}>
              <p>{t('integrations.mcp.rbac')}</p>
            </Callout>
            <Callout icon={<History />}>
              <p>{t('integrations.mcp.history')}</p>
            </Callout>
          </div>
        </Section>

        <Section title={t('integrations.mcp.tools', { n: MCP_TOOLS.length })}>
          <div className="grid gap-2 sm:grid-cols-2">
            {MCP_TOOLS.map((tool) => (
              <button
                key={tool.name}
                type="button"
                onClick={() => selectIntegrations({ kind: 'mcp-tool', name: tool.name })}
                className="group flex flex-col gap-1 rounded-xl border border-border-subtle bg-surface p-3 text-left transition-colors hover:border-primary/40 hover:bg-surface-raised"
              >
                <span className="flex items-center gap-2">
                  <Wrench className="size-3.5 text-text-muted group-hover:text-primary" />
                  <code className="flex-1 truncate font-mono text-[12.5px] font-semibold text-foreground">{tool.name}</code>
                  <ArrowRight className="size-3.5 text-text-muted opacity-0 transition-opacity group-hover:opacity-100" />
                </span>
                <span className="line-clamp-2 text-[12.5px] leading-relaxed text-text-secondary">{tool.description[locale]}</span>
              </button>
            ))}
          </div>
        </Section>
      </article>
    </DocColumns>
  )
}

/** One MCP tool: what it does, its arguments, a sample call. */
export function McpToolDetail({ tool, origin }: { tool: McpTool; origin: string }) {
  const { t, locale } = useI18n()
  return (
    <DocColumns aside={<CodeTabs key={tool.name} samples={mcpToolSamples(tool, origin)} title={t('integrations.mcp.call')} />}>
      <article className="space-y-8">
        <DocHeader eyebrow={t('integrations.mcp.tool')} title={tool.title[locale]}>
          <div className="flex items-center gap-2 rounded-xl border border-border-subtle bg-surface-raised py-1.5 pr-1.5 pl-3">
            <Plug className="size-3.5 shrink-0 text-text-muted" />
            <code className="min-w-0 flex-1 truncate font-mono text-[13px] text-foreground">{tool.name}</code>
            <CopyButton text={tool.name} className="text-text-muted hover:bg-surface-overlay hover:text-foreground" />
          </div>
          <p className="text-[14px] leading-relaxed text-text-secondary">{tool.description[locale]}</p>
        </DocHeader>

        <Section title={t('integrations.mcp.arguments')}>
          {tool.params.length ? (
            <ul className="divide-y divide-border-subtle rounded-xl border border-border-subtle bg-surface px-4">
              {tool.params.map((p) => (
                <li key={p.name} className="py-2.5">
                  <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                    <code className="font-mono text-[12.5px] font-semibold text-foreground">{p.name}</code>
                    <span className="font-mono text-[11.5px] text-text-muted">{p.type}</span>
                    {p.required && <span className="rounded px-1 text-[10px] font-semibold tracking-wide text-warning uppercase">{t('integrations.required')}</span>}
                  </div>
                  <p className="mt-1 text-[13px] leading-relaxed text-text-secondary">{p.description[locale]}</p>
                </li>
              ))}
            </ul>
          ) : (
            <p className="text-[13px] text-text-muted">{t('integrations.mcp.noArguments')}</p>
          )}
        </Section>

        <div className="space-y-2">
          <Callout icon={<ShieldCheck />}>
            <p>{t('integrations.mcp.toolReadOnly')}</p>
          </Callout>
          <Callout icon={<Users />}>
            <p>{around(t('integrations.mcp.toolRbac'), 'endpoint', <code className="font-mono text-xs text-foreground">POST /mcp</code>)}</p>
          </Callout>
        </div>
      </article>
    </DocColumns>
  )
}
