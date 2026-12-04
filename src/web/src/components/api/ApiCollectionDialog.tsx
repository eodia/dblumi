import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Loader2 } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { ConnectionGlyph } from '@/components/ui/driver-icon'
import { IconPicker } from '@/components/ui/look'
import { ComboboxChips } from '@/components/ui/combobox-chips'
import { connectionsApi, type Connection, type CreateConnectionInput } from '@/api/connections'
import { sharingApi } from '@/api/sharing'
import { useAuthStore } from '@/stores/auth.store'
import { canManageConnection } from '@/lib/permissions'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { ENVIRONMENTS, envBadgeStyle } from '@/components/connections/ConnectionModal'
import { Tip } from '@/components/ui/tooltip'

/** Creation / edition form of an API collection (a connection of driver `http`), shown in the connection dialog. */
export function ApiCollectionForm({ editing, onClose }: { editing: Connection | null | undefined; onClose: () => void }) {
  const qc = useQueryClient()
  const { t } = useI18n()
  const { user } = useAuthStore()
  const canShare = !editing || canManageConnection(user, editing)
  const opts = editing?.options ?? {}

  const [name, setName] = useState(editing?.name ?? '')
  const [baseUrl, setBaseUrl] = useState(editing?.host ?? '')
  const [environment, setEnvironment] = useState(editing?.environment ?? '')
  const [color, setColor] = useState<string | null>(editing?.color ?? null)
  const [icon, setIcon] = useState<string | null>(editing?.icon ?? null)
  const [tlsVerify, setTlsVerify] = useState(opts['tlsVerify'] !== 'false')
  const [followRedirects, setFollowRedirects] = useState(opts['followRedirects'] !== 'false')
  const [timeoutMs, setTimeoutMs] = useState(opts['timeoutMs'] ?? '30000')

  const [shareGroupIds, setShareGroupIds] = useState<string[]>([])
  const [shareUserIds, setShareUserIds] = useState<string[]>([])
  const { data: groupsData } = useQuery({ queryKey: ['sharing', 'groups'], queryFn: sharingApi.groups, enabled: canShare, staleTime: 60_000 })
  const { data: usersData } = useQuery({ queryKey: ['sharing', 'users'], queryFn: sharingApi.users, enabled: canShare, staleTime: 60_000 })
  const { data: sharesData } = useQuery({
    queryKey: ['connection-shares', editing?.id],
    queryFn: () => connectionsApi.getConnectionShares(editing!.id),
    enabled: !!editing?.id && canShare,
  })
  const [sharesSynced, setSharesSynced] = useState(false)
  if (sharesData && !sharesSynced) {
    setShareGroupIds((sharesData.groups ?? []).map((g) => g.id))
    setShareUserIds((sharesData.users ?? []).map((u) => u.id))
    setSharesSynced(true)
  }

  const mutation = useMutation({
    mutationFn: async () => {
      const timeout = Math.min(300000, Math.max(1, Number(timeoutMs) || 30000))
      const payload: CreateConnectionInput = {
        name: name.trim(),
        driver: 'http',
        ssl: false,
        host: baseUrl.trim(),
        options: { tlsVerify: String(tlsVerify), followRedirects: String(followRedirects), timeoutMs: String(timeout) },
        ...(editing || color ? { color } : {}),
        ...(editing || icon ? { icon } : {}),
        ...(environment ? { environment } : {}),
      }
      const result = editing ? await connectionsApi.update(editing.id, payload) : await connectionsApi.create(payload)
      if (canShare && (!editing || sharesSynced)) {
        await connectionsApi.setConnectionShares(editing?.id ?? result.connection.id, shareGroupIds, shareUserIds)
      }
      return result
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ['api-collections'] })
      void qc.invalidateQueries({ queryKey: ['connections'] })
      void qc.invalidateQueries({ queryKey: ['connection-shares'] })
      if (editing) void qc.invalidateQueries({ queryKey: ['api-collection', editing.id] })
      onClose()
    },
  })

  return (
        <form className="flex min-h-0 flex-1 flex-col" onSubmit={(e) => { e.preventDefault(); mutation.mutate() }}>
          <div className="flex-1 space-y-4 overflow-y-auto p-5">
          <div className="space-y-1.5">
            <Label>{t('conn.name')}</Label>
            <div className="flex items-center gap-2">
              <IconPicker
                value={icon}
                onChange={setIcon}
                color={color}
                onColorChange={setColor}
                trigger={
                  <Tip label={t('conn.look')}><Button type="button" variant="outline" size="icon" className="h-9 w-9 flex-shrink-0" aria-label={t('conn.look')}>
                    <ConnectionGlyph conn={{ driver: 'http', environment: environment || null, icon, color }} />
                  </Button></Tip>
                }
              />
              <Input value={name} onChange={(e) => setName(e.target.value)} required autoFocus placeholder={t('api.coll.namePlaceholder')} />
            </div>
          </div>

          <div className="space-y-1.5">
            <Label>{t('api.coll.baseUrl')} <span className="text-text-muted font-normal">{t('conn.environmentOptional')}</span></Label>
            <Input value={baseUrl} onChange={(e) => setBaseUrl(e.target.value)} placeholder="https://api.example.com/v1" className="font-mono text-xs" />
            <p className="text-[11px] text-text-muted">{t('api.coll.baseUrlHint')}</p>
          </div>

          <div className="space-y-1.5">
            <Label>{t('conn.environment')} <span className="text-text-muted font-normal">{t('conn.environmentOptional')}</span></Label>
            <div className="flex items-center gap-2">
              <div className="flex gap-1.5">
                {ENVIRONMENTS.map((e) => (
                  <button
                    key={e}
                    type="button"
                    onClick={() => setEnvironment(environment === e ? '' : e)}
                    className={cn(
                      'px-2 py-0.5 rounded text-[11px] font-semibold uppercase tracking-wide border transition-all',
                      environment === e ? envBadgeStyle(e) : 'bg-transparent text-text-muted border-border hover:border-border-strong hover:text-muted-foreground',
                    )}
                  >
                    {e}
                  </button>
                ))}
              </div>
              <Input
                value={ENVIRONMENTS.includes(environment as (typeof ENVIRONMENTS)[number]) ? '' : environment}
                onChange={(e) => setEnvironment(e.target.value)}
                placeholder="custom…"
                className="h-7 text-xs flex-1"
                maxLength={12}
              />
            </div>
          </div>

          {canShare && (
            <div className="space-y-1.5">
              <Label className="text-xs">{t('admin.connGroups')}</Label>
              <ComboboxChips
                options={[
                  ...(groupsData?.groups ?? []).map((g) => ({ id: `g:${g.id}`, label: g.name, color: g.color ?? undefined })),
                  ...(usersData?.users ?? []).map((u) => ({ id: `u:${u.id}`, label: `${u.name} (${u.email})`, minQuery: 3 })),
                ]}
                selected={[...shareGroupIds.map((id) => `g:${id}`), ...shareUserIds.map((id) => `u:${id}`)]}
                onChange={(ids) => {
                  setShareGroupIds(ids.filter((id) => id.startsWith('g:')).map((id) => id.slice(2)))
                  setShareUserIds(ids.filter((id) => id.startsWith('u:')).map((id) => id.slice(2)))
                }}
                placeholder={t('admin.addMembers')}
              />
              <p className="text-[11px] text-text-muted">{t('conn.shareHint')}</p>
            </div>
          )}

          <div className="grid grid-cols-2 gap-3">
            <label className="flex items-center gap-2 text-sm text-muted-foreground">
              <Switch checked={tlsVerify} onCheckedChange={setTlsVerify} />{t('api.coll.tlsVerify')}
            </label>
            <label className="flex items-center gap-2 text-sm text-muted-foreground">
              <Switch checked={followRedirects} onCheckedChange={setFollowRedirects} />{t('api.settings.followRedirects')}
            </label>
            <div className="col-span-2 flex items-center gap-2 text-sm text-muted-foreground">
              {t('api.settings.timeout')}
              <Input type="number" min={1} max={300000} className="h-7 w-28 text-xs" value={timeoutMs} onChange={(e) => setTimeoutMs(e.target.value)} />
              ms
            </div>
          </div>

          {mutation.error && <p className="text-xs text-destructive">{(mutation.error as Error).message}</p>}
          </div>
          <div className="flex justify-end gap-2 border-t border-border-subtle px-5 py-3">
            <Button type="button" variant="ghost" size="sm" onClick={onClose}>{t('conn.cancel')}</Button>
            <Button type="submit" size="sm" disabled={mutation.isPending || !name.trim()}>
              {mutation.isPending && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
              {editing ? t('conn.save') : t('conn.create')}
            </Button>
          </div>
        </form>
  )
}
