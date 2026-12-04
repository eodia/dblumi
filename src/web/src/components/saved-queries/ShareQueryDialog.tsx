import { useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { sharingApi } from '@/api/sharing'
import { savedQueriesApi } from '@/api/saved-queries'
import { useI18n } from '@/i18n'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import { ComboboxChips } from '@/components/ui/combobox-chips'

/** Who reads a saved query, and who edits it with its owner. */
export function ShareQueryDialog({ queryId, onClose }: { queryId: string | null; onClose: () => void }) {
  const { t } = useI18n()
  const qc = useQueryClient()
  const [shareIds, setShareIds] = useState<string[]>([])
  const [collabIds, setCollabIds] = useState<string[]>([])
  const [synced, setSynced] = useState<string | null>(null)

  const { data: groupsData } = useQuery({ queryKey: ['sharing', 'groups'], queryFn: sharingApi.groups, staleTime: 60_000, enabled: !!queryId })
  const { data: usersData } = useQuery({ queryKey: ['sharing', 'users'], queryFn: sharingApi.users, staleTime: 60_000, enabled: !!queryId })
  const { data: shares } = useQuery({
    queryKey: ['query-shares', queryId],
    queryFn: () => savedQueriesApi.getShares(queryId!),
    enabled: !!queryId,
  })
  if (shares && queryId && synced !== queryId) {
    setShareIds([
      ...shares.groups.filter((g) => !g.collaborative).map((g) => `g:${g.id}`),
      ...shares.users.filter((u) => !u.collaborative).map((u) => `u:${u.id}`),
    ])
    setCollabIds([
      ...shares.groups.filter((g) => g.collaborative).map((g) => `g:${g.id}`),
      ...shares.users.filter((u) => u.collaborative).map((u) => `u:${u.id}`),
    ])
    setSynced(queryId)
  }

  const close = () => { setSynced(null); setShareIds([]); setCollabIds([]); onClose() }
  const options = [
    ...(groupsData?.groups ?? []).map((g) => ({ id: `g:${g.id}`, label: g.name, color: g.color ?? undefined })),
    ...(usersData?.users ?? []).map((u) => ({ id: `u:${u.id}`, label: `${u.name} (${u.email})`, minQuery: 3 })),
  ]
  const ids = (list: string[], prefix: 'g:' | 'u:') => list.filter((id) => id.startsWith(prefix)).map((id) => id.slice(2))

  return (
    <Dialog open={queryId !== null} onOpenChange={(o) => { if (!o) close() }}>
      <DialogContent className="sm:max-w-sm bg-card border-border-subtle">
        <DialogHeader><DialogTitle className="text-base">{t('sq.shareTitle')}</DialogTitle></DialogHeader>
        <div className="space-y-3">
          <div className="space-y-1.5">
            <Label className="text-xs">{t('sq.share')}</Label>
            <ComboboxChips
              options={options}
              selected={shareIds}
              onChange={(next) => { setShareIds(next); setCollabIds((prev) => prev.filter((id) => !next.includes(id))) }}
              placeholder={t('admin.addMembers')}
            />
          </div>
          <div className="space-y-1.5">
            <Label className="text-xs">{t('sq.collaborative')}</Label>
            <p className="text-[11px] text-muted-foreground">{t('sq.collaborativeHint')}</p>
            <ComboboxChips
              options={options}
              selected={collabIds}
              onChange={(next) => { setCollabIds(next); setShareIds((prev) => prev.filter((id) => !next.includes(id))) }}
              placeholder={t('admin.addMembers')}
            />
          </div>
        </div>
        <DialogFooter>
          <Button variant="ghost" size="sm" onClick={close}>{t('common.cancel')}</Button>
          <Button size="sm" onClick={() => {
            if (!queryId) return
            savedQueriesApi.setShares(queryId, ids(shareIds, 'g:'), ids(shareIds, 'u:'), ids(collabIds, 'g:'), ids(collabIds, 'u:')).then(() => {
              void qc.invalidateQueries({ queryKey: ['saved-queries'] })
              void qc.invalidateQueries({ queryKey: ['query-shares'] })
              close()
            })
          }}>{t('sheet.save')}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
