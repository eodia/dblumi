import { FileImage, FileSpreadsheet, FileText, Paperclip, Presentation, X } from 'lucide-react'
import { type ClipboardEvent, type DragEvent, useRef, useState } from 'react'
import { toast } from 'sonner'
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import type { CopilotFile } from '@/stores/copilot.store'
import { Tip } from '@/components/ui/tooltip'

/**
 * The files of a message to the copilot (from insights): PDF, Excel, Word, PowerPoint, text, CSV,
 * images. Read in the browser and sent with the message; the server reads them.
 */

const MAX_FILES = 5
const MAX_BYTES = 10 * 1024 * 1024
const MAX_TOTAL_BYTES = 20 * 1024 * 1024
const MAX_IMAGE_BYTES = 5 * 1024 * 1024
const IMAGES = ['png', 'jpg', 'jpeg', 'gif', 'webp']
const EXTENSIONS = [
  'pdf', 'xlsx', 'xlsm', 'docx', 'pptx', 'csv', 'tsv', 'txt', 'md', 'markdown', 'json', 'xml', 'sql',
  'log', 'yaml', 'yml', 'html', 'htm', ...IMAGES,
]
const ACCEPT = EXTENSIONS.map((e) => `.${e}`).join(',')

const extensionOf = (name: string) => /\.([a-z0-9]+)$/i.exec(name)?.[1]?.toLowerCase() ?? ''

function readDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => resolve(String(reader.result))
    reader.onerror = () => reject(reader.error)
    reader.readAsDataURL(file)
  })
}

type Attached = CopilotFile & { id: string; size: number; data: string }

/** The files of the message being written: added by the button, a drop or a paste. */
export function useAttachments() {
  const { t } = useI18n()
  const [files, setFiles] = useState<Attached[]>([])
  const [dragging, setDragging] = useState(false)
  const current = useRef(files)
  current.current = files
  const add = async (list: Iterable<File>) => {
    const picked: Attached[] = []
    let total = current.current.reduce((n, f) => n + f.size, 0)
    for (const file of list) {
      const ext = extensionOf(file.name)
      const image = IMAGES.includes(ext)
      if (!EXTENSIONS.includes(ext)) {
        toast.error(t('copilot.files.format', { name: file.name }))
        continue
      }
      if (file.size > (image ? MAX_IMAGE_BYTES : MAX_BYTES)) {
        toast.error(t(image ? 'copilot.files.imageTooBig' : 'copilot.files.tooBig', { name: file.name }))
        continue
      }
      if (current.current.length + picked.length >= MAX_FILES) {
        toast.error(t('copilot.files.tooMany', { max: MAX_FILES }))
        break
      }
      if (total + file.size > MAX_TOTAL_BYTES) {
        toast.error(t('copilot.files.totalTooBig', { name: file.name }))
        continue
      }
      try {
        const url = await readDataUrl(file)
        const data = url.replace(/^data:[^,]*,/, '')
        picked.push({
          id: `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`,
          name: file.name,
          size: file.size,
          type: file.type,
          data,
          ...(image ? { src: `data:${file.type || `image/${ext === 'jpg' ? 'jpeg' : ext}`};base64,${data}` } : {}),
        })
        total += file.size
      } catch {
        toast.error(t('copilot.files.unreadable', { name: file.name }))
      }
    }
    if (picked.length) setFiles((f) => [...f, ...picked].slice(0, MAX_FILES))
  }
  return {
    files,
    dragging,
    add,
    remove: (id: string) => setFiles((f) => f.filter((x) => x.id !== id)),
    clear: () => setFiles([]),
    /** Drop files on the field to attach them. */
    dropZone: {
      onDragOver: (e: DragEvent) => {
        if (!e.dataTransfer.types.includes('Files')) return
        e.preventDefault()
        setDragging(true)
      },
      onDragLeave: (e: DragEvent) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDragging(false)
      },
      onDrop: (e: DragEvent) => {
        if (!e.dataTransfer.files.length) return
        e.preventDefault()
        setDragging(false)
        void add(e.dataTransfer.files)
      },
    },
    /** A file pasted in the field — a screenshot, say — is attached. */
    onPaste: (e: ClipboardEvent) => {
      if (!e.clipboardData.files.length) return
      e.preventDefault()
      void add(e.clipboardData.files)
    },
  }
}

export type Attachments = ReturnType<typeof useAttachments>

/** The paper clip that opens the file picker. */
export function AttachButton({ attachments, disabled }: { attachments: Attachments; disabled?: boolean }) {
  const { t } = useI18n()
  const input = useRef<HTMLInputElement>(null)
  return (
    <>
      <input
        ref={input}
        type="file"
        multiple
        accept={ACCEPT}
        hidden
        onChange={(e) => {
          if (e.target.files) void attachments.add(e.target.files)
          e.target.value = ''
        }}
      />
      <Tip label={t('copilot.files.attachHint')}><button
        type="button"
        disabled={disabled}
        onClick={() => input.current?.click()}
        aria-label={t('copilot.files.attach')}
        className="flex h-7 w-7 items-center justify-center rounded-full text-text-muted transition-colors hover:bg-surface-overlay hover:text-foreground disabled:opacity-50"
      >
        <Paperclip className="h-3.5 w-3.5" />
      </button></Tip>
    </>
  )
}

function iconOf(name: string) {
  const ext = extensionOf(name)
  if (IMAGES.includes(ext)) return FileImage
  if (['xlsx', 'xlsm', 'csv', 'tsv'].includes(ext)) return FileSpreadsheet
  if (ext === 'pptx') return Presentation
  return FileText
}

const sizeOf = (bytes: number, locale: string) => {
  const mega = bytes >= 1024 * 1024
  return new Intl.NumberFormat(locale, {
    style: 'unit',
    unit: mega ? 'megabyte' : 'kilobyte',
    maximumFractionDigits: mega ? 1 : 0,
  }).format(mega ? bytes / 1024 / 1024 : Math.max(1, bytes / 1024))
}

/** The attached files: images as thumbnails, opened in full on a click; the others as chips. */
export function AttachmentChips({
  files,
  onRemove,
  tone = 'muted',
  className,
}: {
  files: readonly (CopilotFile & { id?: string })[]
  onRemove?: (id: string) => void
  /** On a coloured bubble, the chips stand out in white. */
  tone?: 'muted' | 'onPrimary'
  className?: string
}) {
  const { t, locale } = useI18n()
  const [open, setOpen] = useState<CopilotFile | null>(null)
  if (!files.length) return null
  return (
    <div className={cn('flex flex-wrap items-end gap-1.5', className)}>
      {files.map((f, i) => {
        if (f.src) {
          return (
            <span key={f.id ?? i} className="relative">
              <Tip label={f.name}><button
                type="button"
                onClick={() => setOpen(f)}
                aria-label={t('copilot.files.open', { name: f.name })}
                className={cn(
                  'block h-14 w-14 overflow-hidden rounded-lg border border-border-subtle bg-surface-overlay transition-opacity hover:opacity-90',
                  tone === 'onPrimary' && 'border-primary-foreground/30',
                )}
              >
                <img src={f.src} alt={f.name} className="h-full w-full object-cover" />
              </button></Tip>
              {onRemove && f.id ? (
                <button
                  type="button"
                  onClick={() => onRemove(f.id as string)}
                  aria-label={t('copilot.files.remove', { name: f.name })}
                  className="absolute -right-1.5 -top-1.5 flex h-5 w-5 items-center justify-center rounded-full border border-border-subtle bg-background text-text-muted shadow-sm hover:text-foreground"
                >
                  <X className="h-3 w-3" />
                </button>
              ) : null}
            </span>
          )
        }
        const Icon = iconOf(f.name)
        return (
          <span
            key={f.id ?? i}
            className={cn(
              'inline-flex max-w-[220px] items-center gap-1.5 rounded-lg px-2 py-1 text-[11px]',
              tone === 'onPrimary'
                ? 'bg-primary-foreground/15 text-primary-foreground'
                : 'border border-border-subtle bg-surface-overlay text-foreground',
            )}
          >
            <Icon className={cn('h-3.5 w-3.5 shrink-0', tone === 'muted' && 'text-primary')} />
            <span className="truncate">{f.name}</span>
            {f.size !== undefined ? <span className="shrink-0 opacity-60">{sizeOf(f.size, locale)}</span> : null}
            {onRemove && f.id ? (
              <button
                type="button"
                onClick={() => onRemove(f.id as string)}
                aria-label={t('copilot.files.remove', { name: f.name })}
                className="shrink-0 rounded opacity-60 hover:opacity-100"
              >
                <X className="h-3 w-3" />
              </button>
            ) : null}
          </span>
        )
      })}
      <Dialog open={!!open} onOpenChange={(v) => !v && setOpen(null)}>
        <DialogContent className="w-auto max-w-[min(92vw,1200px)] gap-3 p-3">
          <DialogTitle className="truncate pr-8 text-sm font-medium">{open?.name}</DialogTitle>
          {open?.src ? (
            <img src={open.src} alt={open.name} className="max-h-[80vh] max-w-full rounded-md object-contain" />
          ) : null}
        </DialogContent>
      </Dialog>
    </div>
  )
}
