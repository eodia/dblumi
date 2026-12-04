import { useLayoutEffect, useState, type ReactNode } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { AlertTriangle, Check, CheckCircle2, Clock, Globe, KeyRound, KeySquare, Loader2, Plug, Plus, ShieldCheck, Trash2 } from 'lucide-react'
import { ApiError } from '@/api/client'
import { tokensApi, type IntegrationToken, type TokenSurface } from '@/api/tokens'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select } from '@/components/ui/select'
import { Skeleton } from '@/components/ui/skeleton'
import { Tip } from '@/components/ui/tooltip'
import { useI18n } from '@/i18n'
import { relativeTime } from '@/lib/table-filters'
import { cn } from '@/lib/utils'
import { Callout, CodeTabs, CopyButton } from './code'
import { selectIntegrations, setCreatingToken, useIntegrationsStore } from './integrations.store'
import { createdTokenSamples } from './snippets'
import { expiryDate, tokenStatus, type TokenStatus } from './token-status'

export const TOKENS_KEY = ['integration-tokens'] as const

const SURFACES: readonly { id: TokenSurface; icon: typeof Globe }[] = [
  { id: 'api', icon: Globe },
  { id: 'mcp', icon: Plug },
]
const EXPIRIES = ['30', '90', '365', 'never'] as const

const surfaceKey = (s: TokenSurface) => (s === 'api' ? 'tokens.surface.api' : 'tokens.surface.mcp')
const surfaceHint = (s: TokenSurface) => (s === 'api' ? 'tokens.surface.apiHint' : 'tokens.surface.mcpHint')

function formatDate(iso: string, locale: string, time = false) {
  return new Date(iso).toLocaleString(locale, time ? { dateStyle: 'medium', timeStyle: 'short' } : { dateStyle: 'medium' })
}

const errorText = (err: unknown, fallback: string) => (err instanceof ApiError ? err.message : fallback)

// ── Creation ────────────────────────────────────────────────────────────────

function SurfaceCard({ surface, checked, onToggle }: { surface: (typeof SURFACES)[number]; checked: boolean; onToggle: () => void }) {
  const { t } = useI18n()
  const Icon = surface.icon
  return (
    <button
      type="button"
      role="checkbox"
      aria-checked={checked}
      onClick={onToggle}
      className={cn(
        'relative flex flex-col gap-1.5 rounded-xl border p-3 text-left transition-colors focus-visible:ring-1 focus-visible:ring-ring focus-visible:outline-none',
        checked ? 'border-primary/60 bg-primary/[0.07]' : 'border-border-subtle bg-surface hover:bg-surface-raised',
      )}
    >
      <span className="flex items-center gap-2">
        <span className={cn('flex size-7 items-center justify-center rounded-lg', checked ? 'bg-primary/15 text-primary' : 'bg-surface-overlay text-text-muted')}>
          <Icon className="size-3.5" />
        </span>
        <span className="flex-1 text-[13px] font-medium text-foreground">{t(surfaceKey(surface.id))}</span>
        <span
          className={cn(
            'flex size-4 items-center justify-center rounded border transition-colors',
            checked ? 'border-primary bg-primary text-primary-foreground' : 'border-border-strong',
          )}
        >
          {checked && <Check className="size-3" strokeWidth={3} />}
        </span>
      </span>
      <span className="text-[12px] leading-relaxed text-text-secondary">{t(surfaceHint(surface.id))}</span>
    </button>
  )
}

function CreateForm({ onCreated }: { onCreated: (token: string, surfaces: TokenSurface[], expiresDays: number | null) => void }) {
  const { t, locale } = useI18n()
  const qc = useQueryClient()
  const [name, setName] = useState('')
  const [surfaces, setSurfaces] = useState<TokenSurface[]>(['api', 'mcp'])
  const [expires, setExpires] = useState<string>('90')
  const [error, setError] = useState('')
  const days = expires === 'never' ? null : Number(expires)
  const until = expiryDate(days, Date.now())
  const create = useMutation({
    mutationFn: () => tokensApi.create({ name: name.trim(), surfaces, expiresDays: days }),
    onSuccess: (res) => {
      void qc.invalidateQueries({ queryKey: TOKENS_KEY })
      onCreated(res.token, surfaces, days)
    },
    onError: (err) => setError(errorText(err, t('tokens.error'))),
  })
  const toggle = (s: TokenSurface) => setSurfaces((cur) => (cur.includes(s) ? cur.filter((x) => x !== s) : SURFACES.map((x) => x.id).filter((x) => x === s || cur.includes(x))))
  const valid = name.trim().length > 0 && surfaces.length > 0
  return (
    <form
      className="space-y-5"
      onSubmit={(e) => {
        e.preventDefault()
        setError('')
        if (valid) create.mutate()
      }}
    >
      <div className="space-y-1.5">
        <Label htmlFor="token-name">{t('tokens.form.name')}</Label>
        <Input id="token-name" value={name} maxLength={100} placeholder={t('tokens.form.namePlaceholder')} onChange={(e) => setName(e.target.value)} autoFocus />
        <p className="text-[11.5px] text-text-muted">{t('tokens.form.nameHint')}</p>
      </div>
      <div className="space-y-1.5">
        <Label>{t('tokens.form.surfaces')}</Label>
        <div className="grid gap-2 sm:grid-cols-2">
          {SURFACES.map((s) => (
            <SurfaceCard key={s.id} surface={s} checked={surfaces.includes(s.id)} onToggle={() => toggle(s.id)} />
          ))}
        </div>
        {surfaces.length === 0 && <p className="text-[11.5px] text-destructive">{t('tokens.form.surfacesRequired')}</p>}
      </div>
      <div className="space-y-1.5">
        <Label>{t('tokens.form.expires')}</Label>
        <div className="flex flex-wrap items-center gap-3">
          <Select value={expires} onValueChange={setExpires} className="h-8 w-40" aria-label={t('tokens.form.expires')}>
            {EXPIRIES.map((v) => (
              <option key={v} value={v}>
                {v === 'never' ? t('tokens.expires.never') : t('tokens.expires.days', { n: v })}
              </option>
            ))}
          </Select>
          <span className="text-[12px] text-text-muted">
            {until ? t('tokens.form.expiresOn', { date: until.toLocaleDateString(locale, { dateStyle: 'long' }) }) : t('tokens.form.neverExpires')}
          </span>
        </div>
        {!until && (
          <p className="flex items-center gap-1.5 text-[11.5px] text-warning">
            <AlertTriangle className="size-3.5" /> {t('tokens.form.neverWarning')}
          </p>
        )}
      </div>
      {error && <div className="rounded-md border border-destructive/30 bg-destructive/10 px-3 py-2 text-xs text-destructive">{error}</div>}
      <DialogFooter>
        <Button type="button" variant="outline" onClick={() => setCreatingToken(false)}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" disabled={!valid || create.isPending}>
          {create.isPending ? <Loader2 className="size-3.5 animate-spin" /> : <KeySquare className="size-3.5" />}
          {t('tokens.form.submit')}
        </Button>
      </DialogFooter>
    </form>
  )
}

function Reveal({ token, surfaces, origin }: { token: string; surfaces: TokenSurface[]; origin: string }) {
  const { t } = useI18n()
  return (
    <div className="min-w-0 space-y-4">
      <div className="flex items-center gap-2 rounded-xl border border-primary/40 bg-primary/[0.07] py-1.5 pr-1.5 pl-3">
        <KeyRound className="size-4 shrink-0 text-primary" />
        <code className="min-w-0 flex-1 font-mono text-[12.5px] break-all text-foreground select-all">{token}</code>
        <CopyButton
          text={token}
          label={t('tokens.copy')}
          message={t('tokens.copied')}
          className="h-8 bg-primary px-3 font-medium text-primary-foreground hover:bg-primary/90"
        />
      </div>
      <Callout icon={<AlertTriangle />} tone="warning">
        <p>{t('tokens.created.once')}</p>
      </Callout>
      <div className="space-y-1.5">
        <div className="text-[11px] font-semibold tracking-wider text-text-muted uppercase">{t('tokens.created.snippets')}</div>
        <CodeTabs samples={createdTokenSamples(origin, token, surfaces)} className="[&_pre]:max-h-56" />
      </div>
      <DialogFooter>
        <Button onClick={() => setCreatingToken(false)}>
          <Check className="size-3.5" /> {t('tokens.created.done')}
        </Button>
      </DialogFooter>
    </div>
  )
}

/** Name, surfaces and expiry, then the token shown once with snippets ready to paste. */
export function CreateTokenDialog({ origin }: { origin: string }) {
  const { t } = useI18n()
  const open = useIntegrationsStore((s) => s.creating)
  const [created, setCreated] = useState<{ token: string; surfaces: TokenSurface[] } | null>(null)
  // Reset when it opens (not when it closes, so the content doesn't change during the fade-out).
  useLayoutEffect(() => {
    if (open) setCreated(null)
  }, [open])
  return (
    <Dialog open={open} onOpenChange={setCreatingToken}>
      <DialogContent
        className="max-h-[90vh] overflow-y-auto sm:max-w-[600px]"
        // The token shows only once: a stray click outside must not lose it.
        onInteractOutside={(e) => {
          if (created) e.preventDefault()
        }}
      >
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            {created ? <CheckCircle2 className="size-4 text-primary" /> : <KeySquare className="size-4 text-primary" />}
            {created ? t('tokens.created.title') : t('tokens.new')}
          </DialogTitle>
          <DialogDescription className="text-xs">{created ? t('tokens.created.description') : t('tokens.form.description')}</DialogDescription>
        </DialogHeader>
        {created ? <Reveal token={created.token} surfaces={created.surfaces} origin={origin} /> : <CreateForm onCreated={(token, surfaces) => setCreated({ token, surfaces })} />}
      </DialogContent>
    </Dialog>
  )
}

// ── List ────────────────────────────────────────────────────────────────────

const STATUS: Record<TokenStatus, { key: 'tokens.status.active' | 'tokens.status.expiring' | 'tokens.status.expired'; cls: string }> = {
  active: { key: 'tokens.status.active', cls: 'bg-emerald-500/12 text-emerald-500 ring-emerald-500/25' },
  expiring: { key: 'tokens.status.expiring', cls: 'bg-amber-500/12 text-amber-500 ring-amber-500/25' },
  expired: { key: 'tokens.status.expired', cls: 'bg-red-500/12 text-red-500 ring-red-500/25' },
}

function StatusBadge({ status }: { status: TokenStatus }) {
  const { t } = useI18n()
  const s = STATUS[status]
  return (
    <span className={cn('inline-flex items-center gap-1.5 rounded-full px-2 py-0.5 text-[11px] font-medium ring-1 ring-inset', s.cls)}>
      <span className="size-1.5 rounded-full bg-current" />
      {t(s.key)}
    </span>
  )
}

function SurfaceBadge({ surface }: { surface: TokenSurface }) {
  const { t } = useI18n()
  const Icon = surface === 'api' ? Globe : Plug
  return (
    <span className="inline-flex items-center gap-1 rounded-md border border-border-subtle bg-surface-raised px-1.5 py-0.5 text-[11px] font-medium text-text-secondary">
      <Icon className="size-3" />
      {t(surfaceKey(surface))}
    </span>
  )
}

function When({ iso, now, empty }: { iso: string | null; now: number; empty: string }) {
  const { locale } = useI18n()
  if (!iso) return <span className="text-text-muted">{empty}</span>
  return (
    <Tip label={formatDate(iso, locale, true)}>
      <span className="cursor-default">{relativeTime(Date.parse(iso), now, locale)}</span>
    </Tip>
  )
}

function RevokeDialog({ token, onClose }: { token: IntegrationToken | null; onClose: () => void }) {
  const { t } = useI18n()
  const qc = useQueryClient()
  const revoke = useMutation({
    mutationFn: (id: string) => tokensApi.revoke(id),
    onSuccess: () => {
      toast.success(t('tokens.revoked'))
      void qc.invalidateQueries({ queryKey: TOKENS_KEY })
      onClose()
    },
    onError: (err) => toast.error(errorText(err, t('tokens.error'))),
  })
  return (
    <Dialog open={!!token} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="sm:max-w-[440px]">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <Trash2 className="size-4 text-destructive" /> {t('tokens.revokeTitle')}
          </DialogTitle>
          <DialogDescription className="text-[13px] leading-relaxed">{t('tokens.revokeText', { name: token?.name ?? '' })}</DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button variant="destructive" disabled={revoke.isPending} onClick={() => token && revoke.mutate(token.id)}>
            {revoke.isPending && <Loader2 className="size-3.5 animate-spin" />}
            {t('tokens.revoke')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

function InfoCard({ icon, title, children, onClick }: { icon: ReactNode; title: string; children: ReactNode; onClick?: () => void }) {
  const body = (
    <>
      <span className="flex size-8 items-center justify-center rounded-lg bg-primary/10 text-primary [&_svg]:size-4">{icon}</span>
      <span className="text-[13px] font-medium text-foreground">{title}</span>
      <span className="text-[12px] leading-relaxed text-text-secondary">{children}</span>
    </>
  )
  const cls = 'flex flex-col items-start gap-2 rounded-xl border border-border-subtle bg-surface p-4 text-left'
  return onClick ? (
    <button type="button" onClick={onClick} className={cn(cls, 'transition-colors hover:border-primary/40 hover:bg-surface-raised')}>
      {body}
    </button>
  ) : (
    <div className={cls}>{body}</div>
  )
}

function EmptyTokens() {
  const { t } = useI18n()
  return (
    <div className="flex flex-col items-center gap-4 rounded-xl border border-dashed border-border-subtle px-6 py-14 text-center">
      <div className="relative">
        <div className="absolute inset-0 rounded-full bg-primary/20 blur-2xl" />
        <div className="relative flex size-16 items-center justify-center rounded-2xl border border-border-subtle bg-surface-raised shadow-sm">
          <KeySquare className="size-7 text-primary" />
        </div>
        <div className="absolute -right-2 -bottom-1 flex size-7 items-center justify-center rounded-lg border border-border-subtle bg-surface shadow-sm">
          <Plug className="size-3.5 text-text-muted" />
        </div>
      </div>
      <div className="space-y-1">
        <div className="text-sm font-medium text-foreground">{t('tokens.empty')}</div>
        <p className="max-w-sm text-[13px] leading-relaxed text-text-secondary">{t('tokens.emptyText')}</p>
      </div>
      <Button size="sm" onClick={() => setCreatingToken(true)}>
        <Plus className="size-3.5" /> {t('tokens.new')}
      </Button>
    </div>
  )
}

/** The user's integration tokens: what they are for, the list, creation and revocation. */
export function TokensSection() {
  const { t, locale } = useI18n()
  const { data, isLoading, isError, refetch } = useQuery({ queryKey: TOKENS_KEY, queryFn: tokensApi.list })
  const [revoking, setRevoking] = useState<IntegrationToken | null>(null)
  const tokens = data?.tokens ?? []
  const now = Date.now()
  return (
    <div className="mx-auto w-full max-w-5xl space-y-8 px-6 py-8 lg:px-10">
      <header className="flex flex-wrap items-start gap-4">
        <div className="min-w-0 flex-1 space-y-2">
          <div className="text-[11px] font-semibold tracking-wider text-primary uppercase">{t('integrations.title')}</div>
          <h1 className="text-2xl font-semibold tracking-tight text-foreground">{t('tokens.title')}</h1>
          <p className="max-w-2xl text-[14px] leading-relaxed text-text-secondary">{t('tokens.description')}</p>
        </div>
        <Button onClick={() => setCreatingToken(true)}>
          <Plus className="size-4" /> {t('tokens.new')}
        </Button>
      </header>

      <div className="grid gap-3 md:grid-cols-3">
        <InfoCard icon={<Globe />} title={t('tokens.surface.api')} onClick={() => selectIntegrations({ kind: 'start' })}>
          {t('tokens.info.api')}
        </InfoCard>
        <InfoCard icon={<Plug />} title={t('tokens.surface.mcp')} onClick={() => selectIntegrations({ kind: 'mcp' })}>
          {t('tokens.info.mcp')}
        </InfoCard>
        <InfoCard icon={<ShieldCheck />} title={t('tokens.info.securityTitle')}>
          {t('tokens.info.security')}
        </InfoCard>
      </div>

      <section className="space-y-3">
        <div className="flex items-center gap-2">
          <h2 className="flex-1 text-[11px] font-semibold tracking-wider text-text-muted uppercase">
            {t('tokens.yours')}
            {tokens.length > 0 && <span className="ml-1.5 font-normal tabular-nums">{tokens.length}</span>}
          </h2>
        </div>
        {isLoading ? (
          <div className="space-y-2 rounded-xl border border-border-subtle p-4">
            {[0, 1, 2].map((i) => (
              <Skeleton key={i} className="h-9" />
            ))}
          </div>
        ) : isError ? (
          <div className="flex items-center gap-3 rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-[13px] text-destructive">
            <AlertTriangle className="size-4 shrink-0" />
            <span className="flex-1">{t('tokens.loadFailed')}</span>
            <Button size="sm" variant="outline" onClick={() => void refetch()}>
              {t('common.retry')}
            </Button>
          </div>
        ) : tokens.length === 0 ? (
          <EmptyTokens />
        ) : (
          <div className="overflow-x-auto rounded-xl border border-border-subtle bg-surface">
            <table className="w-full min-w-[760px] text-[13px]">
              <thead>
                <tr className="border-b border-border-subtle text-left text-[11px] tracking-wide text-text-muted uppercase">
                  <th className="px-4 py-2.5 font-medium">{t('tokens.col.name')}</th>
                  <th className="px-3 py-2.5 font-medium">{t('tokens.col.surfaces')}</th>
                  <th className="px-3 py-2.5 font-medium">{t('tokens.col.created')}</th>
                  <th className="px-3 py-2.5 font-medium">{t('tokens.col.lastUsed')}</th>
                  <th className="px-3 py-2.5 font-medium">{t('tokens.col.expires')}</th>
                  <th className="px-3 py-2.5 font-medium">{t('tokens.col.status')}</th>
                  <th className="w-12 px-3 py-2.5" />
                </tr>
              </thead>
              <tbody className="divide-y divide-border-subtle">
                {tokens.map((token) => {
                  const status = tokenStatus(token, now)
                  return (
                    <tr key={token.id} className={cn('transition-colors hover:bg-surface-raised', status === 'expired' && 'opacity-70')}>
                      <td className="px-4 py-3">
                        <div className="flex items-center gap-3">
                          <span className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-surface-overlay text-text-muted">
                            <KeyRound className="size-3.5" />
                          </span>
                          <div className="min-w-0">
                            <div className="truncate font-medium text-foreground">{token.name}</div>
                            <code className="font-mono text-[11px] text-text-muted">{token.prefix}…</code>
                          </div>
                        </div>
                      </td>
                      <td className="px-3 py-3">
                        <div className="flex flex-wrap gap-1">
                          {token.surfaces.map((s) => (
                            <SurfaceBadge key={s} surface={s} />
                          ))}
                        </div>
                      </td>
                      <td className="px-3 py-3 whitespace-nowrap text-text-secondary">
                        <Tip label={formatDate(token.createdAt, locale, true)}>
                          <span className="cursor-default">{formatDate(token.createdAt, locale)}</span>
                        </Tip>
                      </td>
                      <td className="px-3 py-3 whitespace-nowrap text-text-secondary">
                        <When iso={token.lastUsedAt} now={now} empty={t('tokens.neverUsed')} />
                      </td>
                      <td className="px-3 py-3 whitespace-nowrap text-text-secondary">
                        {token.expiresAt ? (
                          <Tip label={formatDate(token.expiresAt, locale, true)}>
                            <span className="inline-flex cursor-default items-center gap-1.5">
                              <Clock className="size-3 text-text-muted" />
                              {relativeTime(Date.parse(token.expiresAt), now, locale)}
                            </span>
                          </Tip>
                        ) : (
                          <span className="text-text-muted">{t('tokens.never')}</span>
                        )}
                      </td>
                      <td className="px-3 py-3">
                        <StatusBadge status={status} />
                      </td>
                      <td className="px-3 py-3 text-right">
                        <Tip label={t('tokens.revoke')}>
                          <Button
                            size="icon"
                            variant="ghost"
                            className="size-7 text-text-muted hover:bg-destructive/10 hover:text-destructive"
                            aria-label={t('tokens.revoke')}
                            onClick={() => setRevoking(token)}
                          >
                            <Trash2 className="size-3.5" />
                          </Button>
                        </Tip>
                      </td>
                    </tr>
                  )
                })}
              </tbody>
            </table>
          </div>
        )}
        <p className="text-xs text-text-muted">{t('tokens.footnote')}</p>
      </section>
      <RevokeDialog token={revoking} onClose={() => setRevoking(null)} />
    </div>
  )
}
