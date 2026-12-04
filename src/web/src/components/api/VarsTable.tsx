import { useState, type InputHTMLAttributes } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { Check, Eye, EyeOff, KeyRound, Loader2, Lock, LockOpen, Pencil, Plus, Trash2, TriangleAlert, X } from 'lucide-react'
import type { ApiVar } from '@/lib/api-client/types'
import { hasPersonalValue, needsPersonalValue } from '@/lib/api-client/secrets'
import { personalVarsQuery, putPersonalVar } from '@/api/api-client'
import { Checkbox } from '@/components/ui/checkbox'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { GridHead, cellInput, errorMessage } from './common'
import { Tip } from '@/components/ui/tooltip'

/** Where the personal values of a table's variables live: the collection (`environmentId: null`) or an environment. */
export type PersonalScope = { collectionId: string; environmentId: string | null }

/** A secret typed in a password field, with an eye to show what is being typed (never a stored value). */
function SecretInput({ className, value, onChange, ...rest }: Omit<InputHTMLAttributes<HTMLInputElement>, 'value' | 'onChange' | 'type'> & {
  value: string
  onChange: (v: string) => void
}) {
  const { t } = useI18n()
  const [shown, setShown] = useState(false)
  return (
    <span className={cn('flex min-w-0 items-center', className)}>
      <input {...rest} className={cn(cellInput, 'flex-1')} type={shown ? 'text' : 'password'} autoComplete="new-password" value={value} onChange={(e) => onChange(e.target.value)} />
      {value && (
        <Tip label={shown ? t('api.secret.hide') : t('api.secret.show')}><button type="button" aria-label={shown ? t('api.secret.hide') : t('api.secret.show')} className="mr-1 rounded p-0.5 text-text-muted hover:text-foreground" onClick={() => setShown(!shown)}>
          {shown ? <EyeOff className="h-3 w-3" /> : <Eye className="h-3 w-3" />}
        </button></Tip>
      )}
    </span>
  )
}

/** The user's personal value of a variable: set, replace or clear it; it is never shown. */
function PersonalCell({ v, has, scope }: { v: ApiVar; has: boolean; scope: PersonalScope }) {
  const { t } = useI18n()
  const qc = useQueryClient()
  const [editing, setEditing] = useState(false)
  const [value, setValue] = useState('')
  const name = v.name.trim()
  const save = useMutation({
    mutationFn: (next: string | null) => putPersonalVar(scope.collectionId, { environmentId: scope.environmentId, name, value: next }),
    onSuccess: (list, next) => {
      qc.setQueryData(personalVarsQuery(scope.collectionId).queryKey, list)
      setEditing(false)
      setValue('')
      toast.success(next ? t('api.personal.saved', { name }) : t('api.personal.cleared', { name }))
    },
    onError: (e) => toast.error(errorMessage(e)),
  })
  if (!name) return null
  if (editing) {
    return (
      <span className="flex min-w-0 flex-1 items-center">
        <SecretInput
          className="flex-1"
          autoFocus
          value={value}
          placeholder={t('api.personal.placeholder')}
          onChange={setValue}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && value) save.mutate(value)
            if (e.key === 'Escape') { e.stopPropagation(); setEditing(false); setValue('') }
          }}
        />
        <Tip label={t('api.personal.save')}><button aria-label={t('api.personal.save')} className="rounded p-0.5 text-emerald-500 disabled:opacity-40" disabled={!value || save.isPending} onClick={() => save.mutate(value)}>
          {save.isPending ? <Loader2 className="h-3 w-3 animate-spin" /> : <Check className="h-3 w-3" />}
        </button></Tip>
        <Tip label={t('common.cancel')}><button aria-label={t('common.cancel')} className="mr-1 rounded p-0.5 text-text-muted hover:text-foreground" onClick={() => { setEditing(false); setValue('') }}><X className="h-3 w-3" /></button></Tip>
      </span>
    )
  }
  if (has) {
    return (
      <span className="flex min-w-0 flex-1 items-center gap-1 px-2">
        <Tip label={t('api.personal.overrides')}><span className="flex items-center gap-1 truncate rounded bg-emerald-500/10 px-1.5 py-0.5 text-[10px] text-emerald-500">
          <KeyRound className="h-3 w-3 shrink-0" />{t('api.personal.active')}
        </span></Tip>
        <span className="flex-1" />
        <Tip label={t('api.personal.replace')}><button aria-label={t('api.personal.replace')} className="rounded p-0.5 text-text-muted hover:text-foreground" onClick={() => setEditing(true)}><Pencil className="h-3 w-3" /></button></Tip>
        <Tip label={t('api.personal.clear')}><button aria-label={t('api.personal.clear')} className="rounded p-0.5 text-text-muted hover:text-destructive" disabled={save.isPending} onClick={() => save.mutate(null)}><Trash2 className="h-3 w-3" /></button></Tip>
      </span>
    )
  }
  if (needsPersonalValue(v, false)) {
    return (
      <Tip label={t('api.personal.requiredHint')}><button className="mx-2 flex min-w-0 items-center gap-1 truncate rounded bg-amber-500/10 px-1.5 py-0.5 text-[10px] text-amber-500 hover:bg-amber-500/20" onClick={() => setEditing(true)}>
        <TriangleAlert className="h-3 w-3 shrink-0" />{t('api.personal.required')}
      </button></Tip>
    )
  }
  return (
    <Tip label={t('api.personal.setHint')}><button className="mx-2 flex items-center gap-1 rounded px-1 py-0.5 text-[10px] text-text-muted opacity-0 hover:text-foreground group-hover:opacity-100 focus:opacity-100" onClick={() => setEditing(true)}>
      <KeyRound className="h-3 w-3" />{t('api.personal.set')}
    </button></Tip>
  )
}

/** Variables with an optional secret flag: environments, collection and folder vars; with `personal`, the user's own values. */
export function VarsTable({ vars, onChange, readOnly, allowSecret, personal }: {
  vars: ApiVar[]
  onChange: (v: ApiVar[]) => void
  readOnly: boolean
  allowSecret: boolean
  personal?: PersonalScope | undefined
}) {
  const { t } = useI18n()
  const { data: personalVars } = useQuery({ ...personalVarsQuery(personal?.collectionId ?? ''), enabled: !!personal })
  const set = (i: number, patch: Partial<ApiVar>) => onChange(vars.map((v, j) => (j === i ? { ...v, ...patch } : v)))
  return (
    <div className="rounded-md border border-border">
      <GridHead>
        <span className="w-8" />
        <span className="flex-1 px-2 py-1">{t('api.kv.name')}</span>
        <span className="flex-[2] px-2 py-1 border-l border-border">{t('api.kv.value')}</span>
        {allowSecret && <span className="w-16 px-2 py-1 border-l border-border text-center">{t('api.env.secret')}</span>}
        {personal && (
          <Tip label={t('api.personal.columnHint')}><span className="w-48 px-2 py-1 border-l border-border">{t('api.personal.column')}</span></Tip>
        )}
        <span className="w-8" />
      </GridHead>
      {vars.map((v, i) => {
        const has = !!personal && hasPersonalValue(personalVars, personal.environmentId, v.name)
        return (
          <div key={i} className={cn('group flex items-center border-b border-border last:border-b-0', !v.enabled && 'opacity-60')}>
            <span className="flex w-8 justify-center"><Checkbox className="h-3.5 w-3.5" checked={v.enabled} disabled={readOnly} onCheckedChange={(c) => set(i, { enabled: c === true })} /></span>
            <input className={cn(cellInput, 'flex-1')} value={v.name} disabled={readOnly} onChange={(e) => set(i, { name: e.target.value })} />
            {v.secret ? (
              <SecretInput
                className={cn('flex-[2] border-l border-border', has && 'opacity-60')}
                value={v.value ?? ''}
                disabled={readOnly}
                placeholder={v.hasValue ? t('api.env.secretKept') : t('api.personal.sharedEmpty')}
                onChange={(value) => set(i, { value })}
              />
            ) : (
              <input
                className={cn(cellInput, 'flex-[2] border-l border-border', has && 'opacity-60')}
                value={v.value ?? ''}
                disabled={readOnly}
                onChange={(e) => set(i, { value: e.target.value })}
              />
            )}
            {allowSecret && (
              <span className="flex w-16 justify-center border-l border-border">
                <Tip label={v.secret ? t('api.env.secretOn') : t('api.env.secretOff')}><button aria-label={v.secret ? t('api.env.secretOn') : t('api.env.secretOff')}
                  className={cn('rounded p-1', v.secret ? 'text-amber-500' : 'text-text-muted hover:text-foreground')}
                  disabled={readOnly}
                  onClick={() => set(i, { secret: !v.secret })}
                >
                  {v.secret ? <Lock className="h-3.5 w-3.5" /> : <LockOpen className="h-3.5 w-3.5" />}
                </button></Tip>
              </span>
            )}
            {personal && (
              <span className="flex w-48 min-w-0 items-center border-l border-border">
                <PersonalCell v={v} has={has} scope={personal} />
              </span>
            )}
            <span className="flex w-8 justify-center">
              {!readOnly && <Tip label={t('common.delete')}><button aria-label={t('common.delete')} className="rounded p-0.5 text-text-muted opacity-0 hover:text-destructive group-hover:opacity-100" onClick={() => onChange(vars.filter((_, j) => j !== i))}><Trash2 className="h-3 w-3" /></button></Tip>}
            </span>
          </div>
        )
      })}
      {!readOnly && (
        <button className="flex w-full items-center gap-1 px-2 py-1 text-[11px] text-text-muted hover:bg-surface-raised hover:text-foreground" onClick={() => onChange([...vars, { name: '', value: '', secret: false, enabled: true }])}>
          <Plus className="h-3 w-3" />{t('api.kv.add')}
        </button>
      )}
    </div>
  )
}

/** What the server expects: an untouched stored secret is sent as `null` (kept). */
export function varsForSave(vars: ApiVar[]): ApiVar[] {
  return vars
    .filter((v) => v.name.trim())
    .map((v) => {
      const out: ApiVar = { name: v.name.trim(), value: v.value, secret: v.secret, enabled: v.enabled }
      if (v.secret && v.hasValue && !v.value) out.value = null
      return out
    })
}
