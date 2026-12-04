import { ChevronDown, ShieldCheck, Users, UsersRound } from 'lucide-react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import type { AccessLevel, ColumnAccess, GroupKind, Right } from '@/api/permissions'
import type { TranslationKey } from '@/i18n'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'

export const ACCESS_TEXT: Record<AccessLevel, TranslationKey> = {
  none: 'perm.access.none',
  restricted: 'perm.access.restricted',
  read: 'perm.access.read',
  write: 'perm.access.write',
  ddl: 'perm.access.ddl',
}

export const COLUMN_ACCESS_TEXT: Record<ColumnAccess, TranslationKey> = {
  read: 'perm.column.read',
  masked: 'perm.column.masked',
  hidden: 'perm.column.hidden',
}

export const RIGHT_TEXT: Record<Right, { label: TranslationKey; help: TranslationKey }> = {
  create_connections: { label: 'perm.right.create_connections', help: 'perm.right.create_connections.help' },
  manage_connections: { label: 'perm.right.manage_connections', help: 'perm.right.manage_connections.help' },
  manage_users: { label: 'perm.right.manage_users', help: 'perm.right.manage_users.help' },
  manage_permissions: { label: 'perm.right.manage_permissions', help: 'perm.right.manage_permissions.help' },
  generate_data: { label: 'perm.right.generate_data', help: 'perm.right.generate_data.help' },
}

/** Shows what went wrong, as the API worded it. */
export function fail(err: unknown) {
  toast.error(err instanceof Error ? err.message : String(err))
}

/** The system groups keep their stored (French) names unless renamed: shown in the UI language. */
export function useGroupName() {
  const { t } = useI18n()
  return (g: { name: string; kind: GroupKind }) =>
    g.kind === 'admin' && g.name === 'Administrateurs'
      ? t('group.admin')
      : g.kind === 'all' && g.name === 'Tous'
        ? t('group.all')
        : g.name
}

export function GroupTile({ kind, color, className }: { kind: GroupKind; color?: string | null; className?: string }) {
  const Icon = kind === 'admin' ? ShieldCheck : kind === 'all' ? UsersRound : Users
  return (
    <span
      className={cn(
        'inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-full',
        kind === 'admin' && 'bg-rose-500/15 text-rose-300 [[data-theme=light]_&]:bg-rose-50 [[data-theme=light]_&]:text-rose-600',
        kind === 'all' && 'bg-surface-overlay text-text-secondary',
        kind === 'custom' && !color && 'bg-primary/10 text-primary',
        className,
      )}
      style={kind === 'custom' && color ? { backgroundColor: `${color}26`, color } : undefined}
    >
      <Icon className="h-4 w-4" />
    </span>
  )
}

export function KindChip({ kind }: { kind: GroupKind }) {
  const { t } = useI18n()
  return (
    <span
      className={cn(
        'rounded border px-1.5 py-0.5 text-[9px] font-bold uppercase tracking-widest',
        kind === 'custom'
          ? 'border-primary/30 bg-primary/10 text-primary'
          : 'border-border bg-surface-overlay text-text-secondary',
      )}
    >
      {kind === 'custom' ? t('group.kind.custom') : t('group.kind.system')}
    </span>
  )
}

export function AccessDot({ access, className }: { access: AccessLevel; className?: string }) {
  return (
    <span
      className={cn(
        'inline-block h-2 w-2 shrink-0 rounded-full',
        access === 'none' && 'bg-zinc-600 [[data-theme=light]_&]:bg-zinc-300',
        access === 'restricted' && 'bg-amber-500',
        access === 'read' && 'bg-emerald-500',
        access === 'write' && 'bg-sky-500',
        access === 'ddl' && 'bg-violet-500',
        className,
      )}
    />
  )
}

/** A soft notice: what a screen does, a rule to remember. */
export function Notice({ children, tone = 'info', className }: { children: React.ReactNode; tone?: 'info' | 'warn'; className?: string }) {
  return (
    <div
      className={cn(
        'rounded-lg border px-3 py-2 text-xs',
        tone === 'info'
          ? 'border-sky-500/30 bg-sky-500/10 text-sky-200 [[data-theme=light]_&]:border-sky-200 [[data-theme=light]_&]:bg-sky-50 [[data-theme=light]_&]:text-sky-900'
          : 'border-amber-500/30 bg-amber-500/10 text-amber-200 [[data-theme=light]_&]:border-amber-200 [[data-theme=light]_&]:bg-amber-50 [[data-theme=light]_&]:text-amber-900',
        className,
      )}
    >
      {children}
    </div>
  )
}

/**
 * Picks an access level. With `inherited`, an « Inherited · level » choice
 * comes first: it removes the grant at this scope. Without it, no grant reads as none.
 */
export function AccessSelect({
  value,
  onChange,
  levels,
  inherited,
  disabled,
  label,
  labels,
}: {
  value: AccessLevel | 'inherit'
  onChange: (v: AccessLevel | 'inherit') => void
  levels: readonly AccessLevel[]
  inherited?: AccessLevel | undefined
  disabled?: boolean
  label: string
  /** Replaces the level names, for scopes where they mean something else (API collections). */
  labels?: Partial<Record<AccessLevel, TranslationKey>> | undefined
}) {
  const { t } = useI18n()
  const text = (a: AccessLevel) => t(labels?.[a] ?? ACCESS_TEXT[a])
  const inheritText = (a: AccessLevel) => t('perm.inherited', { access: text(a) })
  const shown: AccessLevel = value === 'inherit' ? (inherited ?? 'none') : value
  // Without a level above, no grant simply means none.
  const inherits = value === 'inherit' && inherited !== undefined
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild disabled={disabled}>
        <Button
          variant="outline"
          size="sm"
          aria-label={label}
          className={cn('h-7 w-full justify-between gap-2 px-2 text-xs font-normal', inherits && 'text-muted-foreground')}
        >
          <span className="flex min-w-0 items-center gap-2">
            <AccessDot access={shown} />
            <span className="truncate">{inherits ? inheritText(shown) : text(shown)}</span>
          </span>
          <ChevronDown className="h-3 w-3 opacity-50" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="min-w-48">
        {inherited !== undefined && (
          <>
            <DropdownMenuItem className="gap-2 text-xs text-muted-foreground" onClick={() => value !== 'inherit' && onChange('inherit')}>
              <AccessDot access={inherited} />
              {inheritText(inherited)}
            </DropdownMenuItem>
            <DropdownMenuSeparator />
          </>
        )}
        {levels.map((a) => (
          <DropdownMenuItem key={a} className="gap-2 text-xs" onClick={() => a !== (inherits ? value : shown) && onChange(a)}>
            <AccessDot access={a} />
            <span className="flex-1">{text(a)}</span>
            {!labels?.[a] && <span className="text-[10px] text-text-muted">{t(`perm.access.${a}.short` as TranslationKey)}</span>}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  )
}
