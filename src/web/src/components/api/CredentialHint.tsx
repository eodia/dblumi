import { useState } from 'react'
import { KeyRound, Loader2, ShieldAlert } from 'lucide-react'
import type { ApiAuth, KV } from '@/lib/api-client/types'
import { credentialCandidates, type CredentialCandidate } from '@/lib/api-client/secrets'
import { useI18n } from '@/i18n'
import { Tip } from '@/components/ui/tooltip'

/** The literal credentials of a request or scope, each with a "convert to secret" action. */
export function CredentialHint({ spec, onConvert }: {
  spec: { auth: ApiAuth; headers: KV[] }
  onConvert: (c: CredentialCandidate) => void | Promise<void>
}) {
  const { t } = useI18n()
  const [busy, setBusy] = useState<number | null>(null)
  const candidates = credentialCandidates(spec)
  if (!candidates.length) return null
  return (
    <div className="mb-2 flex flex-col gap-1">
      {candidates.map((c, i) => (
        <div key={i} className="flex items-center gap-2 rounded-md border border-amber-500/30 bg-amber-500/5 px-2 py-1 text-[11px]">
          <ShieldAlert className="h-3.5 w-3.5 shrink-0 text-amber-500" />
          <span className="flex-1 truncate text-text-muted">{t('api.secret.literal', { where: c.label })}</span>
          <Tip label={t('api.secret.convertHint', { name: c.suggested })}><button
            className="flex items-center gap-1 rounded px-1.5 py-0.5 text-amber-600 hover:bg-amber-500/15 disabled:opacity-50 dark:text-amber-400"
            disabled={busy !== null}
            onClick={async () => { setBusy(i); try { await onConvert(c) } finally { setBusy(null) } }}
          >
            {busy === i ? <Loader2 className="h-3 w-3 animate-spin" /> : <KeyRound className="h-3 w-3" />}{t('api.secret.convert')}
          </button></Tip>
        </div>
      ))}
    </div>
  )
}
