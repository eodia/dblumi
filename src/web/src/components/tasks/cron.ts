import type { TranslationKey } from '@/i18n'

export type SchedulePreset = 'hourly' | 'daily' | 'weekdays' | 'weekly' | 'monthly' | 'custom'

export type Schedule = {
  preset: SchedulePreset
  /** HH:MM (minute only for hourly). */
  time: string
  /** 0 = Sunday … 6 = Saturday (weekly). */
  weekday: number
  /** 1 … 28 (monthly). */
  monthDay: number
  custom: string
}

export const defaultSchedule: Schedule = { preset: 'daily', time: '02:00', weekday: 1, monthDay: 1, custom: '0 2 * * *' }

const pad = (n: number) => String(n).padStart(2, '0')

function splitTime(time: string): [number, number] {
  const [h = Number.NaN, m = Number.NaN] = time.split(':').map((x) => Number.parseInt(x, 10))
  return [Number.isFinite(h) ? Math.min(23, Math.max(0, h)) : 0, Number.isFinite(m) ? Math.min(59, Math.max(0, m)) : 0]
}

/** The 5-field cron expression of a schedule. */
export function toCron(s: Schedule): string {
  const [h, m] = splitTime(s.time)
  switch (s.preset) {
    case 'hourly': return `${m} * * * *`
    case 'daily': return `${m} ${h} * * *`
    case 'weekdays': return `${m} ${h} * * 1-5`
    case 'weekly': return `${m} ${h} * * ${s.weekday}`
    case 'monthly': return `${m} ${h} ${s.monthDay} * *`
    default: return s.custom.trim()
  }
}

const num = (s: string, max: number) => (/^\d+$/.test(s) && Number(s) <= max ? Number(s) : null)

/** The preset a cron expression matches, else `custom`. */
export function fromCron(cron: string): Schedule {
  const fields = cron.trim().split(/\s+/)
  const base = { ...defaultSchedule, custom: cron.trim() }
  if (fields.length !== 5) return { ...base, preset: 'custom' }
  const [mi, ho, dom, mon, dow] = fields as [string, string, string, string, string]
  const m = num(mi, 59)
  const h = num(ho, 23)
  if (m === null || mon !== '*') return { ...base, preset: 'custom' }
  if (ho === '*' && dom === '*' && dow === '*') return { ...base, preset: 'hourly', time: `00:${pad(m)}` }
  if (h === null) return { ...base, preset: 'custom' }
  const time = `${pad(h)}:${pad(m)}`
  if (dom === '*' && dow === '*') return { ...base, preset: 'daily', time }
  if (dom === '*' && dow === '1-5') return { ...base, preset: 'weekdays', time }
  const wd = num(dow, 7)
  if (dom === '*' && wd !== null) return { ...base, preset: 'weekly', time, weekday: wd % 7 }
  const md = num(dom, 31)
  if (dow === '*' && md !== null && md >= 1 && md <= 28) return { ...base, preset: 'monthly', time, monthDay: md }
  return { ...base, preset: 'custom' }
}

export function weekdayName(day: number, locale: string): string {
  // 2023-01-01 was a Sunday.
  return new Intl.DateTimeFormat(locale, { weekday: 'long', timeZone: 'UTC' }).format(new Date(Date.UTC(2023, 0, 1 + day)))
}

type T = (key: TranslationKey, replacements?: Record<string, string | number>) => string

/** "Tous les jours à 02:00"; `null` when the expression is not a preset. */
export function describeCron(cron: string, t: T, locale: string): string | null {
  const s = fromCron(cron)
  switch (s.preset) {
    case 'hourly': return t('tasks.desc.hourly', { minute: s.time.slice(3) })
    case 'daily': return t('tasks.desc.daily', { time: s.time })
    case 'weekdays': return t('tasks.desc.weekdays', { time: s.time })
    case 'weekly': return t('tasks.desc.weekly', { day: weekdayName(s.weekday, locale), time: s.time })
    case 'monthly': return t('tasks.desc.monthly', { day: s.monthDay, time: s.time })
    default: return null
  }
}

/** The browser's IANA time zone (default of a new task). */
export function browserTimeZone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC'
  } catch {
    return 'UTC'
  }
}

export function formatBytes(n: number | null | undefined): string {
  if (n == null) return ''
  if (n < 1024) return `${n} B`
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`
  return `${(n / 1024 / 1024 / 1024).toFixed(2)} GB`
}
