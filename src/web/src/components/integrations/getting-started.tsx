import { BookOpen, Download, Gauge, KeySquare, ShieldAlert } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { useI18n } from '@/i18n'
import { Callout, CodeBlock, CodeTabs, DocColumns, DocHeader, InlineCode, Section, around } from './code'
import { setCreatingToken } from './integrations.store'
import { startSamples } from './snippets'

const STATUSES = [
  ['400', 'integrations.start.s400'],
  ['401', 'integrations.start.s401'],
  ['403', 'integrations.start.s403'],
  ['404', 'integrations.start.s404'],
  ['429', 'integrations.start.s429'],
] as const

/** Base URL, authentication, errors and limits: what every call shares. */
export function GettingStarted({ origin }: { origin: string }) {
  const { t } = useI18n()
  const base = origin.replace(/\/+$/, '')
  const problem = JSON.stringify(
    { type: 'https://dblumi.dev/errors/403', title: t('integrations.start.problemTitle'), status: 403 },
    null,
    2,
  )
  const validation = JSON.stringify(
    { success: false, error: { name: 'ZodError', issues: [{ code: 'too_small', path: ['name'], message: t('integrations.start.issueMessage') }] } },
    null,
    2,
  )
  return (
    <DocColumns aside={<CodeTabs samples={startSamples(origin)} title={t('integrations.start.firstCalls')} />}>
      <article className="space-y-8">
        <DocHeader eyebrow={t('integrations.nav.rest')} title={t('integrations.nav.start')}>
          <p className="text-[14px] leading-relaxed text-text-secondary">{t('integrations.start.lead')}</p>
        </DocHeader>

        <Section title={t('integrations.start.baseUrl')}>
          <InlineCode value={`${base}/api/v1`} />
          <p className="text-[13px] leading-relaxed text-text-secondary">{t('integrations.start.baseUrlText')}</p>
        </Section>

        <Section title={t('integrations.start.auth')}>
          <InlineCode value="Authorization: Bearer dbl_…" />
          <p className="text-[13px] leading-relaxed text-text-secondary">{t('integrations.start.authText')}</p>
          <Callout icon={<KeySquare />}>
            <p>{t('integrations.start.surfaceNote')}</p>
          </Callout>
          <Button size="sm" variant="outline" onClick={() => setCreatingToken(true)}>
            <KeySquare className="size-3.5" /> {t('tokens.new')}
          </Button>
        </Section>

        <Section title={t('integrations.start.errors')}>
          <p className="text-[13px] leading-relaxed text-text-secondary">
            {around(t('integrations.start.errorsText'), 'body', <code className="font-mono text-xs text-foreground">{'{ "type", "title", "status" }'}</code>)}
          </p>
          <CodeBlock code={problem} title="403 Forbidden" />
          <p className="text-[13px] leading-relaxed text-text-secondary">{t('integrations.start.validationText')}</p>
          <CodeBlock code={validation} title="400 Bad Request" />
          <ul className="divide-y divide-border-subtle rounded-xl border border-border-subtle bg-surface">
            {STATUSES.map(([status, key]) => (
              <li key={status} className="flex items-baseline gap-3 px-4 py-2 text-[13px]">
                <span className="w-9 shrink-0 font-mono text-xs font-semibold text-amber-500">{status}</span>
                <span className="text-text-secondary">{t(key)}</span>
              </li>
            ))}
          </ul>
        </Section>

        <Section title={t('integrations.start.limits')}>
          <Callout icon={<Gauge />}>
            <p>{t('integrations.start.limitsText')}</p>
          </Callout>
        </Section>

        <Section title={t('integrations.start.security')}>
          <Callout icon={<ShieldAlert />} tone="warning">
            <p>{t('integrations.start.securityText')}</p>
          </Callout>
        </Section>

        <Section title={t('integrations.start.spec')}>
          <p className="text-[13px] leading-relaxed text-text-secondary">{t('integrations.start.specText')}</p>
          <div className="flex flex-wrap gap-2">
            <Button size="sm" variant="outline" asChild>
              <a href="/api/docs/openapi.json" download="dblumi-openapi.json">
                <Download className="size-3.5" /> openapi.json
              </a>
            </Button>
            <Button size="sm" variant="outline" asChild>
              <a href="/api/docs" target="_blank" rel="noreferrer">
                <BookOpen className="size-3.5" /> Swagger UI
              </a>
            </Button>
          </div>
        </Section>
      </article>
    </DocColumns>
  )
}
