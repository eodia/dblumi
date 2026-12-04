import { useState } from 'react'
import { Loader2 } from 'lucide-react'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { useI18n } from '@/i18n'
import { closeApiDialog } from './api.store'

export function NameDialog({ title, value, onSubmit }: { title: string; value: string; onSubmit: (name: string) => void | Promise<void> }) {
  const { t } = useI18n()
  const [name, setName] = useState(value)
  const [busy, setBusy] = useState(false)
  const submit = async () => {
    const v = name.trim()
    if (!v) return
    setBusy(true)
    try {
      await onSubmit(v)
      closeApiDialog()
    } finally {
      setBusy(false)
    }
  }
  return (
    <Dialog open onOpenChange={(o) => { if (!o) closeApiDialog() }}>
      <DialogContent className="sm:max-w-xs bg-card border-border-subtle">
        <DialogHeader><DialogTitle className="text-base">{title}</DialogTitle></DialogHeader>
        <form className="py-2" onSubmit={(e) => { e.preventDefault(); void submit() }}>
          <Input value={name} onChange={(e) => setName(e.target.value)} className="text-sm" autoFocus onFocus={(e) => e.currentTarget.select()} />
        </form>
        <DialogFooter>
          <Button variant="ghost" size="sm" onClick={closeApiDialog}>{t('common.cancel')}</Button>
          <Button size="sm" disabled={busy || !name.trim()} onClick={() => void submit()}>
            {busy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}{t('api.ok')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

export function ConfirmDialog({ title, message, onConfirm }: { title: string; message: string; onConfirm: () => void | Promise<void> }) {
  const { t } = useI18n()
  const [busy, setBusy] = useState(false)
  return (
    <Dialog open onOpenChange={(o) => { if (!o) closeApiDialog() }}>
      <DialogContent className="sm:max-w-sm bg-card border-border-subtle">
        <DialogHeader><DialogTitle className="text-base">{title}</DialogTitle></DialogHeader>
        <p className="text-sm text-muted-foreground">{message}</p>
        <DialogFooter>
          <Button variant="ghost" size="sm" onClick={closeApiDialog}>{t('common.cancel')}</Button>
          <Button
            variant="destructive"
            size="sm"
            disabled={busy}
            onClick={async () => {
              setBusy(true)
              try { await onConfirm(); closeApiDialog() } finally { setBusy(false) }
            }}
          >
            {busy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}{t('common.delete')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
