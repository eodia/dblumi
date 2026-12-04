import { useEffect, useState, type ReactElement } from 'react'
import { Ban, ImagePlus, Shapes, Smile, Upload } from 'lucide-react'
import { DynamicIcon, iconNames, type IconName } from 'lucide-react/dynamic'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { EMOJI_GROUPS, ICON_GROUPS } from '@/lib/icon-library'
import { cn } from '@/lib/utils'
import { useI18n } from '@/i18n'
import { Tip } from './tooltip'

/**
 * Colours and pictograms, as insights dresses its folders: a named colour of the
 * palette, and a lucide name, an emoji (`emoji:🚚`) or a small image (`img:…`).
 */

export const LOOK_COLORS = [
  'gray', 'red', 'orange', 'amber', 'yellow', 'lime', 'green', 'emerald', 'teal',
  'cyan', 'sky', 'blue', 'indigo', 'violet', 'purple', 'pink', 'rose',
] as const
export type LookColor = (typeof LOOK_COLORS)[number]

export const LOOK_HEX: Record<LookColor, string> = {
  gray: '#71717a',
  red: '#ef4444',
  orange: '#f97316',
  amber: '#f59e0b',
  yellow: '#eab308',
  lime: '#84cc16',
  green: '#22a33a',
  emerald: '#10b981',
  teal: '#14b8a6',
  cyan: '#06b6d4',
  sky: '#0ea5e9',
  blue: '#3b82f6',
  indigo: '#6366f1',
  violet: '#8b5cf6',
  purple: '#a855f7',
  pink: '#ec4899',
  rose: '#f43f5e',
}

const COLOR_NAMES: Record<LookColor, { fr: string; en: string }> = {
  gray: { fr: 'Gris', en: 'Gray' },
  red: { fr: 'Rouge', en: 'Red' },
  orange: { fr: 'Orange', en: 'Orange' },
  amber: { fr: 'Ambre', en: 'Amber' },
  yellow: { fr: 'Jaune', en: 'Yellow' },
  lime: { fr: 'Citron vert', en: 'Lime' },
  green: { fr: 'Vert', en: 'Green' },
  emerald: { fr: 'Émeraude', en: 'Emerald' },
  teal: { fr: 'Sarcelle', en: 'Teal' },
  cyan: { fr: 'Cyan', en: 'Cyan' },
  sky: { fr: 'Ciel', en: 'Sky' },
  blue: { fr: 'Bleu', en: 'Blue' },
  indigo: { fr: 'Indigo', en: 'Indigo' },
  violet: { fr: 'Violet', en: 'Violet' },
  purple: { fr: 'Pourpre', en: 'Purple' },
  pink: { fr: 'Rose', en: 'Pink' },
  rose: { fr: 'Rose vif', en: 'Rose' },
}

export function isLookColor(c: string | null | undefined): c is LookColor {
  return !!c && (LOOK_COLORS as readonly string[]).includes(c)
}

/** A stored colour as CSS: a palette name, or a hex colour kept from before the palette. */
export function lookHex(c: string | null | undefined): string | undefined {
  if (isLookColor(c)) return LOOK_HEX[c]
  return c && /^#[0-9a-f]{3,8}$/i.test(c) ? c : undefined
}

/** A pictogram as stored: a lucide name (kebab-case), `emoji:…` or `img:…`. */
export function LookIcon({ name, className, color }: { name: string | null | undefined; className?: string; color?: string | null | undefined }) {
  if (!name) return null
  if (name.startsWith('emoji:')) {
    return (
      <span className={cn('inline-flex size-4 shrink-0 items-center justify-center leading-none', className)} style={{ fontSize: '0.95em' }} aria-hidden="true">
        {name.slice(6)}
      </span>
    )
  }
  if (name.startsWith('img:')) {
    const src = name.slice(4)
    if (!/^(https?:\/\/|data:image\/)/i.test(src)) return null
    return <img src={src} alt="" className={cn('size-4 shrink-0 rounded-[3px] object-cover', className)} loading="lazy" />
  }
  return (
    <DynamicIcon
      name={name as IconName}
      className={cn('size-4', className)}
      style={isLookColor(color) ? { color: LOOK_HEX[color] } : undefined}
    />
  )
}

/** The palette's colours as dots, and « none ». */
export function ColorSwatches({ value, onChange }: { value: string | null | undefined; onChange: (c: LookColor | null) => void }) {
  const { t, locale } = useI18n()
  return (
    <div className="flex flex-wrap gap-1.5">
      <Tip label={t('look.noColor')}><button
        type="button"
        onClick={() => onChange(null)}
        aria-label={t('look.noColor')}
        className={cn(
          'inline-flex size-6 items-center justify-center rounded-full border text-muted-foreground',
          !value && 'ring-2 ring-primary ring-offset-1 ring-offset-background',
        )}
      >
        <Ban className="size-3.5" />
      </button></Tip>
      {LOOK_COLORS.map((c) => (
        <Tip key={c} label={COLOR_NAMES[c][locale]}><button
          type="button"
          onClick={() => onChange(c)}
          aria-label={COLOR_NAMES[c][locale]}
          className={cn('size-6 rounded-full', value === c && 'ring-2 ring-primary ring-offset-1 ring-offset-background')}
          style={{ background: LOOK_HEX[c] }}
        /></Tip>
      ))}
    </div>
  )
}

/**
 * An image sent as a pictogram, made small: 96 pixels at most on its longer side,
 * in WebP (PNG where the browser cannot), as a `data:` address.
 */
async function shrinkImage(file: File, max = 96, quality = 0.9): Promise<string> {
  const src = URL.createObjectURL(file)
  try {
    const img = new Image()
    img.src = src
    await img.decode()
    const scale = Math.min(1, max / Math.max(img.naturalWidth || max, img.naturalHeight || max))
    const canvas = document.createElement('canvas')
    canvas.width = Math.max(1, Math.round((img.naturalWidth || max) * scale))
    canvas.height = Math.max(1, Math.round((img.naturalHeight || max) * scale))
    canvas.getContext('2d')?.drawImage(img, 0, 0, canvas.width, canvas.height)
    const webp = canvas.toDataURL('image/webp', quality)
    return webp.startsWith('data:image/webp') ? webp : canvas.toDataURL('image/png')
  } finally {
    URL.revokeObjectURL(src)
  }
}

const KNOWN = new Set<string>(iconNames)
const COMMON_ICONS = ICON_GROUPS.flatMap((g) => g.icons)
const fold = (x: string) => x.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase()
const kindOf = (v: string | null | undefined) => (v?.startsWith('emoji:') ? 'emoji' : v?.startsWith('img:') ? 'image' : 'icon')

/**
 * A pictogram to choose — one of lucide's (by theme, or searched among all of
 * them), an emoji or an image — with its colour above when `onColorChange` is
 * given. Opens from `trigger`.
 */
export function IconPicker({
  value,
  onChange,
  color,
  onColorChange,
  trigger,
}: {
  value: string | null | undefined
  onChange: (icon: string | null) => void
  color?: string | null | undefined
  onColorChange?: (c: LookColor | null) => void
  trigger: ReactElement
}) {
  const { t, locale } = useI18n()
  const [open, setOpen] = useState(false)
  const [tab, setTab] = useState<'icon' | 'emoji' | 'image'>(kindOf(value))
  const [search, setSearch] = useState('')
  const [url, setUrl] = useState('')
  useEffect(() => {
    if (!open) return
    setSearch('')
    setTab(kindOf(value))
    setUrl(value?.startsWith('img:http') ? value.slice(4) : '')
  }, [open, value])
  const choose = (icon: string | null) => {
    onChange(icon)
    setOpen(false)
  }
  const q = fold(search.trim())
  const found = q
    ? [...new Set([...COMMON_ICONS.filter((i) => i.includes(q)), ...iconNames.filter((i) => i.includes(q.replace(/\s+/g, '-')))])].slice(0, 160)
    : []
  const iconButton = (icon: string) => (
    <Tip key={icon} label={icon}><button
      type="button"
      aria-label={icon}
      onClick={() => choose(icon)}
      className={cn(
        'inline-flex size-8 items-center justify-center rounded-md hover:bg-muted',
        value === icon && 'bg-primary/10 text-primary ring-1 ring-primary',
      )}
    >
      <LookIcon name={icon} color={color} />
    </button></Tip>
  )
  const tabs = [
    { value: 'icon' as const, label: t('look.icons'), Icon: Shapes },
    { value: 'emoji' as const, label: t('look.emoji'), Icon: Smile },
    { value: 'image' as const, label: t('look.image'), Icon: ImagePlus },
  ]
  const validUrl = /^https?:\/\//i.test(url.trim())

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>{trigger}</PopoverTrigger>
      <PopoverContent className="max-h-[var(--radix-popover-content-available-height)] w-[22rem] overflow-y-auto p-3" align="start" collisionPadding={8}>
        {onColorChange && (
          <div className="mb-3 border-b pb-3">
            <div className="mb-2 text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t('look.color')}</div>
            <ColorSwatches value={color} onChange={onColorChange} />
          </div>
        )}
        <div className="mb-3 grid grid-cols-3 gap-0.5 rounded-md bg-muted p-0.5" role="tablist">
          {tabs.map(({ value: v, label, Icon }) => (
            <button
              key={v}
              type="button"
              role="tab"
              aria-selected={tab === v}
              onClick={() => setTab(v)}
              className={cn(
                'flex h-7 items-center justify-center gap-1.5 rounded text-xs text-muted-foreground',
                tab === v && 'bg-background font-medium text-foreground shadow-sm',
              )}
            >
              <Icon className="size-3.5" /> {label}
            </button>
          ))}
        </div>
        {tab === 'icon' ? (
          <>
            <Input
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder={t('look.searchIcons', { n: new Intl.NumberFormat(locale).format(iconNames.length) })}
              className="mb-2 h-8"
              autoFocus
            />
            <p className="-mt-1 mb-2 text-[11px] text-muted-foreground">{t('look.englishNames')}</p>
            <div className="max-h-72 space-y-2 overflow-y-auto pr-1">
              {q ? (
                found.length ? (
                  <div className="grid grid-cols-9 gap-0.5">{found.map(iconButton)}</div>
                ) : (
                  <p className="py-6 text-center text-xs text-muted-foreground">{t('look.noIcon', { q: search })}</p>
                )
              ) : (
                ICON_GROUPS.map((g) => (
                  <div key={g.label.en}>
                    <div className="sticky top-0 z-10 bg-popover py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">{g.label[locale]}</div>
                    <div className="grid grid-cols-9 gap-0.5">{g.icons.filter((i) => KNOWN.has(i)).map(iconButton)}</div>
                  </div>
                ))
              )}
            </div>
          </>
        ) : tab === 'emoji' ? (
          <div className="max-h-80 space-y-2 overflow-y-auto pr-1">
            {EMOJI_GROUPS.map((g) => (
              <div key={g.label.en}>
                <div className="sticky top-0 z-10 bg-popover py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">{g.label[locale]}</div>
                <div className="grid grid-cols-9 gap-0.5">
                  {g.emojis.map((e) => (
                    <button
                      key={e}
                      type="button"
                      aria-label={e}
                      onClick={() => choose(`emoji:${e}`)}
                      className={cn('inline-flex size-8 items-center justify-center rounded-md text-lg hover:bg-muted', value === `emoji:${e}` && 'bg-primary/10 ring-1 ring-primary')}
                    >
                      {e}
                    </button>
                  ))}
                </div>
              </div>
            ))}
            <form
              className="flex items-center gap-2 border-t pt-2"
              onSubmit={(e) => {
                e.preventDefault()
                const v = new FormData(e.currentTarget).get('emoji')?.toString().trim()
                if (v) choose(`emoji:${[...v].slice(0, 8).join('')}`)
              }}
            >
              <Input name="emoji" placeholder={t('look.pasteEmoji')} className="h-8 flex-1" />
              <Button type="submit" size="sm" className="h-8">OK</Button>
            </form>
          </div>
        ) : (
          <form
            className="space-y-3"
            onSubmit={(e) => {
              e.preventDefault()
              if (validUrl) choose(`img:${url.trim()}`)
            }}
          >
            <div className="flex items-center gap-3">
              <span className="flex size-14 shrink-0 items-center justify-center overflow-hidden rounded-lg border bg-muted/40">
                {validUrl ? (
                  <img src={url.trim()} alt="" className="size-full object-contain" />
                ) : value?.startsWith('img:data:') ? (
                  <img src={value.slice(4)} alt="" className="size-full object-contain" />
                ) : (
                  <ImagePlus className="size-5 text-muted-foreground" />
                )}
              </span>
              <p className="text-xs text-muted-foreground">{t('look.imageHint')}</p>
            </div>
            <label className="flex h-8 w-full cursor-pointer items-center justify-center gap-2 rounded-md border text-xs hover:bg-muted">
              <Upload className="size-3.5" /> {t('look.upload')}
              <input
                type="file"
                accept="image/png,image/jpeg,image/webp,image/gif,image/svg+xml"
                className="sr-only"
                onChange={async (e) => {
                  const file = e.target.files?.[0]
                  e.target.value = ''
                  if (!file) return
                  try {
                    choose(`img:${await shrinkImage(file)}`)
                  } catch {
                    toast.error(t('look.unreadableImage'))
                  }
                }}
              />
            </label>
            <Input value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://…/logo.png" className="h-8 font-mono text-xs" />
            <div className="flex justify-end">
              <Button type="submit" size="sm" className="h-8" disabled={!validUrl}>{t('look.useImage')}</Button>
            </div>
          </form>
        )}
        <div className="mt-3 flex items-center justify-between border-t pt-2">
          <span className="truncate text-[11px] text-muted-foreground">
            {value ? (value.startsWith('emoji:') ? value.slice(6) : value.startsWith('img:') ? t('look.image') : value) : t('look.noIconSet')}
          </span>
          <Button type="button" variant="ghost" size="sm" className="h-7" onClick={() => choose(null)} disabled={!value}>
            {t('look.remove')}
          </Button>
        </div>
      </PopoverContent>
    </Popover>
  )
}
