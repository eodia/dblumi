import { useState } from 'react'
import { ChevronRight } from 'lucide-react'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { type JsonSchema, type OpenApiDoc, childrenOf, constraintsOf, isNullable, resolve, typeLabel, variantLabel } from './openapi'

const MAX_DEPTH = 8

function Field({ name, schema, required, doc, depth }: { name: string; schema: JsonSchema; required: boolean; doc: OpenApiDoc; depth: number }) {
  const { t } = useI18n()
  const s = resolve(schema, doc).schema
  const kids = childrenOf(schema, doc)
  const nested = depth < MAX_DEPTH && (kids.props.length > 0 || kids.variants.length > 0)
  // Top-level fields show their inside at once; deeper ones on demand.
  const [open, setOpen] = useState(depth < 1)
  const values = s.enum && s.enum.length > 1 ? s.enum : null
  const rules = constraintsOf(s, t)
  return (
    <li className="border-b border-border-subtle last:border-b-0">
      <div className="py-2.5">
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
          {nested && (
            <button
              type="button"
              onClick={() => setOpen(!open)}
              className="-ml-1 inline-flex items-center rounded p-0.5 text-text-muted hover:bg-surface-overlay hover:text-foreground"
              aria-label={open ? t('integrations.collapse') : t('integrations.expand')}
            >
              <ChevronRight className={cn('size-3.5 transition-transform', open && 'rotate-90')} />
            </button>
          )}
          <code className="font-mono text-[12.5px] font-semibold text-foreground">{name}</code>
          <span className="font-mono text-[11.5px] text-text-muted">{typeLabel(schema, doc)}</span>
          {isNullable(s) && <span className="text-[11px] text-text-muted">{t('integrations.orNull')}</span>}
          {required && <span className="rounded px-1 text-[10px] font-semibold tracking-wide text-warning uppercase">{t('integrations.required')}</span>}
          {rules.map((r) => (
            <span key={r} className="rounded bg-surface-overlay px-1.5 py-0.5 font-mono text-[10.5px] text-text-secondary">
              {r}
            </span>
          ))}
        </div>
        {s.description && <p className="mt-1 text-[13px] leading-relaxed text-text-secondary">{s.description}</p>}
        {values && (
          <div className="mt-1.5 flex flex-wrap gap-1">
            {values.slice(0, 40).map((v) => (
              <code key={String(v)} className="rounded border border-border-subtle bg-background px-1.5 py-0.5 font-mono text-[10.5px] text-text-secondary">
                {String(v)}
              </code>
            ))}
            {values.length > 40 && <span className="text-xs text-text-muted">…</span>}
          </div>
        )}
      </div>
      {nested && open && (
        <div className="mb-2.5 ml-1.5 border-l border-border-subtle pl-4">
          <SchemaBody schema={schema} doc={doc} depth={depth + 1} />
        </div>
      )}
    </li>
  )
}

/** The inside of a schema: its fields, or the forms it may take. */
function SchemaBody({ schema, doc, depth }: { schema: JsonSchema; doc: OpenApiDoc; depth: number }) {
  const { t } = useI18n()
  const { props, required, variants } = childrenOf(schema, doc)
  const [variant, setVariant] = useState(0)
  if (variants.length) {
    const current = variants[Math.min(variant, variants.length - 1)]!
    return (
      <div className="py-2">
        <div className="mb-1.5 text-xs text-text-muted">{t('integrations.oneOf')}</div>
        <div className="flex flex-wrap gap-1">
          {variants.map((v, i) => (
            <button
              key={i}
              type="button"
              onClick={() => setVariant(i)}
              className={cn(
                'rounded-md border px-2 py-0.5 font-mono text-[11px] transition-colors',
                i === variant ? 'border-primary/60 bg-primary/10 text-foreground' : 'border-border-subtle text-text-muted hover:bg-surface-overlay',
              )}
            >
              {variantLabel(v, doc, i)}
            </button>
          ))}
        </div>
        {childrenOf(current, doc).props.length ? (
          <SchemaBody key={variant} schema={current} doc={doc} depth={depth + 1} />
        ) : (
          <p className="mt-2 font-mono text-xs text-text-muted">{typeLabel(current, doc)}</p>
        )}
      </div>
    )
  }
  if (!props.length) return <p className="py-2.5 font-mono text-xs text-text-muted">{typeLabel(schema, doc)}</p>
  return (
    <ul>
      {props.map(([name, p]) => (
        <Field key={name} name={name} schema={p} required={required.has(name)} doc={doc} depth={depth} />
      ))}
    </ul>
  )
}

/** A JSON schema as a readable tree: names, types, constraints, nested objects and unions. */
export function SchemaTree({ schema, doc, className }: { schema: JsonSchema; doc: OpenApiDoc; className?: string }) {
  return (
    <div className={cn('rounded-xl border border-border-subtle bg-surface px-4', className)}>
      <SchemaBody schema={schema} doc={doc} depth={0} />
    </div>
  )
}
