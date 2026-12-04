import { Fragment, type ReactNode } from 'react'
import { CircleHelp, ExternalLink } from 'lucide-react'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Tip } from '@/components/ui/tooltip'
import { useI18n } from '@/i18n'

export function downloadText(filename: string, text: string, type: string) {
  const url = URL.createObjectURL(new Blob([text], { type }))
  const a = document.createElement('a')
  a.href = url
  a.download = filename
  document.body.appendChild(a)
  a.click()
  a.remove()
  setTimeout(() => URL.revokeObjectURL(url), 1000)
}

/** A file name made of the visible name (keeps letters, digits, `-` and `_`). */
export function fileSafe(name: string): string {
  return name.normalize('NFKD').replace(/[^\w.-]+/g, '_').replace(/^_+|_+$/g, '') || 'export'
}

/** Text where the `backtick` parts are code. */
function Rich({ text }: { text: string }) {
  return (
    <>
      {text.split('`').map((part, i) => (i % 2
        ? <code key={i} className="rounded bg-surface-raised px-1 font-mono text-[11px] text-foreground">{part}</code>
        : <Fragment key={i}>{part}</Fragment>))}
    </>
  )
}

const DOCS = {
  fr: 'https://eodia.github.io/dblumi/fr/features/api-client/#runner-et-jeux-de-données',
  en: 'https://eodia.github.io/dblumi/features/api-client/#runner-and-datasets',
}

/** The "how does it work" popover of the datasets (runner and dataset editor). */
export function DatasetHelp({ runner = false }: { runner?: boolean }) {
  const { t, locale } = useI18n()
  const label = t('api.ds.help.label')
  const pwd = locale === 'fr' ? 'motDePasse' : 'password'
  return (
    <Popover>
      <PopoverTrigger asChild>
        <Tip label={label}>
          <button type="button" aria-label={label} className="rounded p-0.5 text-text-muted hover:text-foreground">
            <CircleHelp className="h-3.5 w-3.5" />
          </button>
        </Tip>
      </PopoverTrigger>
      <PopoverContent align="start" className="w-[26rem] space-y-2 text-xs leading-relaxed">
        <p className="text-sm font-medium">{t('api.ds.help.title')}</p>
        <p><Rich text={t('api.ds.help.rows')} /></p>
        <p><Rich text={t('api.ds.help.vars')} /></p>
        <p><Rich text={t('api.ds.help.scripts')} /></p>
        {runner && <p className="text-text-muted"><Rich text={t('api.ds.help.noDataset')} /></p>}
        <div>
          <p><Rich text={t('api.ds.help.example')} /></p>
          <pre className="mt-1 rounded bg-surface-raised px-2 py-1.5 font-mono text-[11px] text-foreground">{`email,${pwd}\nalice@example.com,s3cret\nbob@example.com,hunter2`}</pre>
          <pre className="mt-1 rounded bg-surface-raised px-2 py-1.5 font-mono text-[11px] text-foreground">{`{ "login": "{{email}}", "password": "{{${pwd}}}" }`}</pre>
        </div>
        <p className="text-text-muted"><Rich text={t('api.ds.help.files')} /></p>
        <p className="text-text-muted"><Rich text={t('api.ds.help.server')} /></p>
        <a className="inline-flex items-center gap-1 text-primary hover:underline" href={DOCS[locale]} target="_blank" rel="noreferrer">
          {t('api.ds.help.docs')}<ExternalLink className="h-3 w-3" />
        </a>
      </PopoverContent>
    </Popover>
  )
}

export type Choice = { label: string; variant?: 'default' | 'destructive' | 'outline'; onSelect: () => void }

/** A small nested dialog with a message and a few buttons (the cancel button closes it). */
export function ChoiceDialog({ title, message, choices, onClose }: { title: string; message: ReactNode; choices: Choice[]; onClose: () => void }) {
  const { t } = useI18n()
  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose() }}>
      <DialogContent className="sm:max-w-sm bg-card border-border-subtle">
        <DialogHeader><DialogTitle className="text-base">{title}</DialogTitle></DialogHeader>
        <div className="text-sm text-muted-foreground">{message}</div>
        <DialogFooter>
          <Button variant="ghost" size="sm" onClick={onClose}>{t('common.cancel')}</Button>
          {choices.map((c, i) => (
            <Button key={i} size="sm" variant={c.variant ?? 'default'} onClick={() => { onClose(); c.onSelect() }}>{c.label}</Button>
          ))}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
