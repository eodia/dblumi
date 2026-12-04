import { useRef } from 'react'
import { FileKey } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import type { Connection, SshAuthMethod, SshInput } from '@/api/connections'
import type { TranslationKey } from '@/i18n'
import { cn } from '@/lib/utils'

export type SshForm = {
  enabled: boolean
  host: string
  port: number
  user: string
  auth: SshAuthMethod
  /** Secrets: empty = keep the stored one (editing). */
  password: string
  privateKey: string
  passphrase: string
}

export function initialSshForm(conn?: Connection | undefined): SshForm {
  return {
    enabled: conn?.sshEnabled ?? false,
    host: conn?.sshHost ?? '',
    port: conn?.sshPort ?? 22,
    user: conn?.sshUser ?? '',
    auth: conn?.sshAuth ?? 'password',
    password: '',
    privateKey: '',
    passphrase: '',
  }
}

/**
 * The SSH fields of a create/update/test-raw body. A driver without SSH sends
 * nothing (or switches an edited connection's tunnel off); empty secrets are
 * left out so the stored ones are kept.
 */
export function sshPayload(ssh: SshForm, supported: boolean, editing?: Connection | undefined): SshInput {
  if (!supported || !ssh.enabled) return editing?.sshEnabled ? { sshEnabled: false } : {}
  return {
    sshEnabled: true,
    sshHost: ssh.host.trim(),
    sshPort: ssh.port || 22,
    sshUser: ssh.user.trim(),
    sshAuth: ssh.auth,
    ...(ssh.auth === 'password' && ssh.password ? { sshPassword: ssh.password } : {}),
    ...(ssh.auth === 'key' && ssh.privateKey.trim() ? { sshPrivateKey: ssh.privateKey } : {}),
    ...(ssh.auth === 'key' && ssh.passphrase ? { sshPassphrase: ssh.passphrase } : {}),
  }
}

type Props = {
  value: SshForm
  onChange: (next: SshForm) => void
  editing?: Connection | undefined
  t: (key: TranslationKey, replacements?: Record<string, string | number>) => string
}

export function SshSection({ value, onChange, editing, t }: Props) {
  const fileRef = useRef<HTMLInputElement>(null)
  const set = <K extends keyof SshForm>(k: K, v: SshForm[K]) => onChange({ ...value, [k]: v })
  const keyStored = !!editing?.sshHasKey
  const passwordStored = !!editing?.sshHasPassword

  const loadKeyFile = async (file: File | undefined) => {
    if (!file) return
    // Keys are a few KB; anything far bigger is not a key.
    if (file.size > 64 * 1024) return
    set('privateKey', await file.text())
  }

  return (
    <div className="space-y-2">
      <div className="flex items-center gap-2">
        <Switch id="ssh-toggle" checked={value.enabled} onCheckedChange={(checked) => set('enabled', checked)} />
        <Label htmlFor="ssh-toggle" className="text-sm text-muted-foreground cursor-pointer">
          {t('ssh.enable')}
        </Label>
      </div>

      {value.enabled && (
        <div className="space-y-3 rounded-md border border-border-subtle bg-surface-raised/40 p-3">
          <p className="text-[11px] text-text-muted">{t('ssh.hint')}</p>
          <div className="grid grid-cols-3 gap-3">
            <div className="col-span-2 space-y-1.5">
              <Label htmlFor="ssh-host">{t('ssh.host')}</Label>
              <Input id="ssh-host" value={value.host} onChange={(e) => set('host', e.target.value)} placeholder="bastion.example.com" required />
            </div>
            <div className="space-y-1.5">
              <Label htmlFor="ssh-port">{t('ssh.port')}</Label>
              <Input
                id="ssh-port"
                type="number"
                min={1}
                max={65535}
                value={value.port || ''}
                onChange={(e) => set('port', Number(e.target.value))}
                required
              />
            </div>
          </div>

          <div className="grid grid-cols-2 gap-3">
            <div className="space-y-1.5">
              <Label htmlFor="ssh-user">{t('ssh.user')}</Label>
              <Input id="ssh-user" value={value.user} onChange={(e) => set('user', e.target.value)} autoComplete="off" required />
            </div>
            <div className="space-y-1.5">
              <Label id="ssh-auth-label">{t('ssh.auth')}</Label>
              <div role="radiogroup" aria-labelledby="ssh-auth-label" className="flex h-10 gap-1 rounded-md border border-input p-1">
                {(['password', 'key'] as const).map((m) => (
                  <button
                    key={m}
                    type="button"
                    role="radio"
                    aria-checked={value.auth === m}
                    onClick={() => set('auth', m)}
                    className={cn(
                      'flex-1 rounded px-2 text-xs font-medium transition-colors',
                      value.auth === m ? 'bg-surface-overlay text-foreground' : 'text-muted-foreground hover:text-foreground',
                    )}
                  >
                    {m === 'password' ? t('ssh.authPassword') : t('ssh.authKey')}
                  </button>
                ))}
              </div>
            </div>
          </div>

          {value.auth === 'password' ? (
            <div className="space-y-1.5">
              <Label htmlFor="ssh-password">{t('ssh.password')}</Label>
              <Input
                id="ssh-password"
                type="password"
                autoComplete="new-password"
                value={value.password}
                onChange={(e) => set('password', e.target.value)}
                placeholder={passwordStored ? t('conn.passwordUnchanged') : ''}
                required={!passwordStored}
              />
            </div>
          ) : (
            <>
              <div className="space-y-1.5">
                <div className="flex items-center justify-between">
                  <Label htmlFor="ssh-key">{t('ssh.privateKey')}</Label>
                  <Button type="button" variant="ghost" size="sm" className="h-6 gap-1 px-2 text-xs" onClick={() => fileRef.current?.click()}>
                    <FileKey className="h-3 w-3" />
                    {t('ssh.loadKey')}
                  </Button>
                  <input
                    ref={fileRef}
                    type="file"
                    className="hidden"
                    onChange={(e) => {
                      void loadKeyFile(e.target.files?.[0])
                      e.target.value = ''
                    }}
                  />
                </div>
                <textarea
                  id="ssh-key"
                  value={value.privateKey}
                  onChange={(e) => set('privateKey', e.target.value)}
                  placeholder={t('ssh.privateKeyPlaceholder')}
                  rows={4}
                  spellCheck={false}
                  autoComplete="off"
                  required={!keyStored}
                  className="flex w-full resize-y rounded-md border border-input bg-background px-3 py-2 font-mono text-[11px] ring-offset-background placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2"
                />
                {keyStored && <p className="text-[11px] text-text-muted">{t('ssh.privateKeyStored')}</p>}
              </div>
              <div className="space-y-1.5">
                <Label htmlFor="ssh-passphrase">
                  {t('ssh.passphrase')}{' '}
                  <span className="text-text-muted font-normal text-xs">{t('conn.environmentOptional')}</span>
                </Label>
                <Input
                  id="ssh-passphrase"
                  type="password"
                  autoComplete="new-password"
                  value={value.passphrase}
                  onChange={(e) => set('passphrase', e.target.value)}
                  placeholder={editing?.sshHasPassphrase ? t('conn.passwordUnchanged') : ''}
                />
              </div>
            </>
          )}
          <p className="text-[11px] text-text-muted">{t('ssh.knownHosts')}</p>
        </div>
      )}
    </div>
  )
}
