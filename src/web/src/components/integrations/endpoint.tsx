import { useState } from 'react'
import { ChevronRight, Globe, KeyRound, Radio } from 'lucide-react'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { Callout, CodeBlock, CodeTabs, CopyButton, DocColumns, DocHeader, Section, around } from './code'
import { tagLabel } from './labels'
import { type Endpoint, type EndpointResponse, type OpenApiDoc, type OpenApiParameter, constraintsOf, exampleOf, typeLabel } from './openapi'
import { SchemaTree } from './schema-tree'
import { endpointSamples } from './snippets'

const METHOD_CHIP: Record<string, string> = {
  GET: 'bg-emerald-500/15 text-emerald-500',
  POST: 'bg-amber-500/15 text-amber-500',
  PUT: 'bg-blue-500/15 text-blue-500',
  PATCH: 'bg-violet-500/15 text-violet-500',
  DELETE: 'bg-red-500/15 text-red-500',
}

/** The HTTP method as a coloured pill. */
export function MethodChip({ method, className }: { method: string; className?: string }) {
  const m = method.toUpperCase()
  return (
    <span className={cn('inline-flex h-5 shrink-0 items-center justify-center rounded px-1.5 font-mono text-[10.5px] font-bold tracking-tight', METHOD_CHIP[m] ?? 'bg-surface-overlay text-text-muted', className)}>
      {m}
    </span>
  )
}

const IN_KEYS = {
  path: 'integrations.params.path',
  query: 'integrations.params.query',
  header: 'integrations.params.header',
  cookie: 'integrations.params.cookie',
} as const

function Parameters({ params, doc }: { params: readonly OpenApiParameter[]; doc: OpenApiDoc }) {
  const { t } = useI18n()
  return (
    <ul className="divide-y divide-border-subtle rounded-xl border border-border-subtle bg-surface px-4">
      {params.map((p) => {
        const rules = p.schema ? constraintsOf(p.schema, t) : []
        const values = p.schema?.enum && p.schema.enum.length > 1 ? p.schema.enum : null
        return (
          <li key={`${p.in}-${p.name}`} className="py-2.5">
            <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
              <code className="font-mono text-[12.5px] font-semibold text-foreground">{p.name}</code>
              <span className="font-mono text-[11.5px] text-text-muted">{p.schema ? typeLabel(p.schema, doc) : 'string'}</span>
              {p.required && <span className="rounded px-1 text-[10px] font-semibold tracking-wide text-warning uppercase">{t('integrations.required')}</span>}
              {rules.map((r) => (
                <span key={r} className="rounded bg-surface-overlay px-1.5 py-0.5 font-mono text-[10.5px] text-text-secondary">
                  {r}
                </span>
              ))}
            </div>
            {p.description && <p className="mt-1 text-[13px] leading-relaxed text-text-secondary">{p.description}</p>}
            {values && (
              <div className="mt-1.5 flex flex-wrap gap-1">
                {values.map((v) => (
                  <code key={String(v)} className="rounded border border-border-subtle bg-background px-1.5 py-0.5 font-mono text-[10.5px] text-text-secondary">
                    {String(v)}
                  </code>
                ))}
              </div>
            )}
          </li>
        )
      })}
    </ul>
  )
}

const statusTone = (status: string) =>
  status.startsWith('2') ? 'text-emerald-500' : status.startsWith('3') ? 'text-blue-500' : status.startsWith('4') ? 'text-amber-500' : status.startsWith('5') ? 'text-red-500' : 'text-text-muted'

function Response({ response: r, doc }: { response: EndpointResponse; doc: OpenApiDoc }) {
  const { t } = useI18n()
  const [open, setOpen] = useState(false)
  const expandable = !!r.schema
  const head = (
    <>
      {expandable ? (
        <ChevronRight className={cn('size-3.5 shrink-0 text-text-muted transition-transform', open && 'rotate-90')} />
      ) : (
        <span className="size-3.5 shrink-0" />
      )}
      <span className={cn('w-9 shrink-0 font-mono text-xs font-semibold', statusTone(r.status))}>{r.status}</span>
      <span className="min-w-0 flex-1 text-[13px] text-foreground">{r.description || '—'}</span>
      {r.contentType && <span className="hidden shrink-0 font-mono text-[11px] text-text-muted sm:inline">{r.contentType}</span>}
    </>
  )
  return (
    <li>
      {expandable ? (
        <button
          type="button"
          onClick={() => setOpen(!open)}
          aria-expanded={open}
          aria-label={open ? t('integrations.collapse') : t('integrations.expand')}
          className="flex w-full items-center gap-2.5 px-3 py-2.5 text-left transition-colors hover:bg-surface-raised"
        >
          {head}
        </button>
      ) : (
        <div className="flex items-center gap-2.5 px-3 py-2.5">{head}</div>
      )}
      {open && r.schema && (
        <div className="space-y-3 border-t border-border-subtle bg-background/40 px-4 py-3">
          <SchemaTree schema={r.schema} doc={doc} />
        </div>
      )}
    </li>
  )
}

/** A REST endpoint: what it does, what it takes, what it answers, how to call it. */
export function EndpointDetail({ endpoint: e, doc, origin }: { endpoint: Endpoint; doc: OpenApiDoc; origin: string }) {
  const { t } = useI18n()
  const byPlace = (['path', 'query', 'header', 'cookie'] as const)
    .map((place) => ({ place, params: e.parameters.filter((p) => p.in === place) }))
    .filter((g) => g.params.length)
  const ok = e.responses.find((r) => r.status.startsWith('2') && r.schema && r.contentType?.includes('json'))
  const stream = e.responses.some((r) => r.contentType === 'text/event-stream')
  const url = `${origin.replace(/\/+$/, '')}${e.path}`
  return (
    <DocColumns
      aside={
        <>
          <CodeTabs key={e.id} samples={endpointSamples(e, doc, origin)} title={t('integrations.request')} />
          {ok?.schema && <CodeBlock key={`${e.id}-ok`} code={JSON.stringify(exampleOf(ok.schema, doc), null, 2)} title={`${ok.status} · ${t('integrations.responseExample')}`} />}
        </>
      }
    >
      <article className="space-y-8">
        <DocHeader eyebrow={tagLabel(t, e.tag)} title={e.summary}>
          <div className="flex items-center gap-2 rounded-xl border border-border-subtle bg-surface-raised py-1.5 pr-1.5 pl-2">
            <MethodChip method={e.method} />
            <code className="min-w-0 flex-1 truncate font-mono text-[13px] text-foreground">{e.path}</code>
            <CopyButton text={url} className="text-text-muted hover:bg-surface-overlay hover:text-foreground" />
          </div>
          {e.deprecated && (
            <span className="inline-flex rounded bg-warning/15 px-1.5 py-0.5 text-[11px] font-semibold text-warning">{t('integrations.deprecated')}</span>
          )}
          {e.description && <p className="text-[14px] leading-relaxed whitespace-pre-line text-text-secondary">{e.description}</p>}
          <div className="flex items-start gap-2 text-[13px] text-text-secondary">
            {e.public ? (
              <>
                <Globe className="mt-0.5 size-4 shrink-0 text-text-muted" />
                <span>{t('integrations.publicEndpoint')}</span>
              </>
            ) : (
              <>
                <KeyRound className="mt-0.5 size-4 shrink-0 text-text-muted" />
                <span>
                  {around(t('integrations.authNote'), 'header', <code className="font-mono text-xs text-foreground">Authorization: Bearer dbl_…</code>)}
                </span>
              </>
            )}
          </div>
          {stream && (
            <Callout icon={<Radio />}>
              <p>{t('integrations.sseNote')}</p>
            </Callout>
          )}
        </DocHeader>

        {byPlace.map((g) => (
          <Section key={g.place} title={t(IN_KEYS[g.place])}>
            <Parameters params={g.params} doc={doc} />
          </Section>
        ))}

        {e.body && (
          <Section
            title={t('integrations.body')}
            aside={<span className="font-mono text-[11px] text-text-muted">{e.bodyType ?? 'application/json'}{e.bodyRequired ? '' : ` · ${t('integrations.optional')}`}</span>}
          >
            <SchemaTree schema={e.body} doc={doc} />
          </Section>
        )}

        <Section title={t('integrations.responses')}>
          <ul className="divide-y divide-border-subtle overflow-hidden rounded-xl border border-border-subtle bg-surface">
            {e.responses.map((r) => (
              <Response key={r.status} response={r} doc={doc} />
            ))}
          </ul>
          <p className="text-xs leading-relaxed text-text-muted">
            {around(t('integrations.errorNote'), 'body', <code className="font-mono text-text-secondary">{'{ "type", "title", "status" }'}</code>)}
          </p>
        </Section>
      </article>
    </DocColumns>
  )
}
