import { useEffect, useRef, useState } from 'react'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Database, Loader2, Pencil, Search, Trash2 } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { copilotConversationsApi } from '@/api/copilot'
import { groupByAge, shortDate, type ConversationSummary } from '@/lib/copilot-history'
import { forgetCopilotConversations } from '@/stores/copilot.store'
import { cn } from '@/lib/utils'
import { useI18n } from '@/i18n'
import { Tip } from '@/components/ui/tooltip'

const PAGE = 50

type Confirm = { kind: 'one'; conversation: ConversationSummary } | { kind: 'all'; count: number }

/** The saved conversations: search, reopen, rename, delete. */
export function CopilotHistory({
  currentId,
  onOpen,
}: {
  currentId: string | null
  onOpen: (conversation: ConversationSummary) => void
}) {
  const { t, locale } = useI18n()
  const qc = useQueryClient()
  const [search, setSearch] = useState('')
  const [q, setQ] = useState('')
  const [limit, setLimit] = useState(PAGE)
  const [editing, setEditing] = useState<string | null>(null)
  const [draft, setDraft] = useState('')
  const [confirm, setConfirm] = useState<Confirm | null>(null)
  const searchRef = useRef<HTMLInputElement>(null)

  useEffect(() => { searchRef.current?.focus() }, [])

  useEffect(() => {
    const timer = window.setTimeout(() => { setQ(search.trim()); setLimit(PAGE) }, 250)
    return () => window.clearTimeout(timer)
  }, [search])

  const { data, isLoading, isError, isFetching } = useQuery({
    queryKey: ['copilot-conversations', q, limit],
    queryFn: () => copilotConversationsApi.list({ q, limit }),
    placeholderData: keepPreviousData,
  })
  const conversations = data?.conversations ?? []
  const total = data?.total ?? 0

  const refresh = () => qc.invalidateQueries({ queryKey: ['copilot-conversations'] })

  const rename = useMutation({
    mutationFn: ({ id, title }: { id: string; title: string }) => copilotConversationsApi.rename(id, title),
    onSettled: refresh,
  })

  const remove = useMutation({
    mutationFn: async (c: Confirm) => {
      if (c.kind === 'one') await copilotConversationsApi.remove(c.conversation.id)
      else await copilotConversationsApi.removeAll()
    },
    onSuccess: (_, c) => forgetCopilotConversations(c.kind === 'one' ? [c.conversation.id] : 'all'),
    onSettled: () => { setConfirm(null); void refresh() },
  })

  const startRename = (c: ConversationSummary) => {
    setEditing(c.id)
    setDraft(c.title)
  }

  const saveRename = (c: ConversationSummary) => {
    const title = draft.trim()
    setEditing(null)
    if (title && title !== c.title) rename.mutate({ id: c.id, title: title.slice(0, 120) })
  }

  return (
    <div className="flex flex-col h-full min-h-0">
      <div className="p-2 border-b border-border-subtle flex-shrink-0">
        <div className="flex items-center gap-1.5 rounded-md border border-border-subtle bg-surface-overlay px-2 focus-within:border-primary/50">
          <Search className="h-3.5 w-3.5 text-text-muted flex-shrink-0" />
          <input
            ref={searchRef}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder={t('copilot.history.search')}
            aria-label={t('copilot.history.search')}
            className="h-7 w-full bg-transparent text-xs placeholder:text-text-muted focus:outline-none"
          />
          {isFetching && <Loader2 className="h-3 w-3 animate-spin text-text-muted flex-shrink-0" />}
        </div>
      </div>

      <div className="flex-1 overflow-y-auto p-1.5">
        {isLoading ? (
          <p className="p-3 text-xs text-text-muted">{t('copilot.history.loading')}</p>
        ) : isError ? (
          <p className="p-3 text-xs text-destructive">{t('copilot.history.error')}</p>
        ) : conversations.length === 0 ? (
          <p className="p-3 text-xs text-text-muted text-center">{t(q ? 'copilot.history.noMatch' : 'copilot.history.empty')}</p>
        ) : (
          groupByAge(conversations).map(({ group, items }) => (
            <div key={group} className="mb-2">
              <div className="px-2 py-1 text-[10px] font-semibold uppercase tracking-wide text-text-muted">
                {t(`copilot.history.${group}`)}
              </div>
              {items.map((c) => (
                <div
                  key={c.id}
                  className={cn(
                    'group/conv flex items-center gap-1 rounded-md px-2 py-1.5 hover:bg-surface-raised',
                    c.id === currentId && 'bg-primary/10',
                  )}
                >
                  {editing === c.id ? (
                    <input
                      autoFocus
                      value={draft}
                      maxLength={120}
                      onChange={(e) => setDraft(e.target.value)}
                      onBlur={() => saveRename(c)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') { e.preventDefault(); saveRename(c) }
                        if (e.key === 'Escape') { e.preventDefault(); setEditing(null) }
                      }}
                      aria-label={t('copilot.history.rename')}
                      className="h-6 flex-1 min-w-0 rounded border border-primary/50 bg-background px-1.5 text-xs focus:outline-none"
                    />
                  ) : (
                    <button
                      type="button"
                      onClick={() => onOpen(c)}
                      onDoubleClick={() => startRename(c)}
                      className="flex-1 min-w-0 text-left"
                    >
                      <div className="flex items-center gap-1.5">
                        <span className="truncate text-xs text-foreground">{c.title}</span>
                        {c.id === currentId && (
                          <span className="flex-shrink-0 rounded bg-primary/15 px-1 text-[9px] text-primary">{t('copilot.history.current')}</span>
                        )}
                      </div>
                      <div className="flex items-center gap-1 text-[10px] text-text-muted">
                        <span className="flex-shrink-0">{shortDate(c.updatedAt, locale)}</span>
                        <span>·</span>
                        <Database className="h-2.5 w-2.5 flex-shrink-0" />
                        <span className="truncate">
                          {c.connectionName ?? t('copilot.history.noConnection')}
                          {c.database ? ` / ${c.database}` : ''}
                        </span>
                      </div>
                    </button>
                  )}
                  {editing !== c.id && (
                    <div className="flex flex-shrink-0 items-center opacity-0 group-hover/conv:opacity-100 focus-within:opacity-100">
                      <Tip label={t('copilot.history.rename')}><Button variant="ghost" size="sm" className="h-5 w-5 p-0"
                        aria-label={t('copilot.history.rename')} onClick={() => startRename(c)}>
                        <Pencil className="h-3 w-3" />
                      </Button></Tip>
                      <Tip label={t('copilot.history.delete')}><Button variant="ghost" size="sm" className="h-5 w-5 p-0 hover:text-destructive"
                        aria-label={t('copilot.history.delete')} onClick={() => setConfirm({ kind: 'one', conversation: c })}>
                        <Trash2 className="h-3 w-3" />
                      </Button></Tip>
                    </div>
                  )}
                </div>
              ))}
            </div>
          ))
        )}
        {conversations.length < total && (
          <Button variant="ghost" size="sm" className="w-full h-7 text-xs" onClick={() => setLimit((l) => l + PAGE)}>
            {t('copilot.history.more')}
          </Button>
        )}
      </div>

      {total > 0 && !q && (
        <div className="flex-shrink-0 border-t border-border-subtle p-1.5">
          <Button variant="ghost" size="sm" className="w-full h-7 text-xs text-text-muted hover:text-destructive gap-1.5"
            onClick={() => setConfirm({ kind: 'all', count: total })}>
            <Trash2 className="h-3 w-3" />
            {t('copilot.history.deleteAll')}
          </Button>
        </div>
      )}

      <Dialog open={confirm !== null} onOpenChange={(o) => { if (!o && !remove.isPending) setConfirm(null) }}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t(confirm?.kind === 'all' ? 'copilot.history.deleteAll' : 'copilot.history.delete')}</DialogTitle>
            <DialogDescription>
              {confirm?.kind === 'one'
                ? t('copilot.history.confirmDelete', { title: confirm.conversation.title })
                : confirm?.kind === 'all'
                  ? t('copilot.history.confirmDeleteAll', { count: confirm.count })
                  : null}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="ghost" onClick={() => setConfirm(null)} disabled={remove.isPending}>
              {t('copilot.history.cancel')}
            </Button>
            <Button variant="destructive" disabled={remove.isPending} onClick={() => confirm && remove.mutate(confirm)}>
              {remove.isPending && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
              {t('copilot.history.delete')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
