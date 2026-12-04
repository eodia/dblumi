import { useRef, useState, type ReactNode } from 'react'
import { Eye, EyeOff, FileUp, Plus, Trash2, Upload, Wand2 } from 'lucide-react'
import { toast } from 'sonner'
import {
  ASSERT_OPS, MAX_UPLOAD_BYTES, UNARY_ASSERT_OPS,
  type ApiAssert, type ApiAuth, type ApiBody, type ApiBodyMode, type ApiRequestSpec, type AssertOp, type KV, type MultipartField,
} from '@/lib/api-client/types'
import { base64Size, convertBody } from '@/lib/api-client/binary'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { useI18n, type TranslationKey } from '@/i18n'
import { cn } from '@/lib/utils'
import { CodeEditor } from './CodeEditor'
import { GridHead, KvTable, cellInput, formatBytes, selectClass } from './common'
import { VarInput } from './VarInput'
import { Select } from '@/components/ui/select'
import { Tip } from '@/components/ui/tooltip'

type Patch = (p: Partial<ApiRequestSpec>) => void

const BODY_MODES: ApiBodyMode[] = ['none', 'json', 'text', 'xml', 'form', 'multipart', 'graphql', 'binary']

function Label({ children }: { children: ReactNode }) {
  return <span className="text-[11px] font-medium text-text-muted">{children}</span>
}

// ── Body ────────────────────────────────────────


function readFileBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const r = new FileReader()
    r.onload = () => {
      const s = String(r.result)
      resolve(s.slice(s.indexOf(',') + 1))
    }
    r.onerror = () => reject(r.error)
    r.readAsDataURL(file)
  })
}

/** The file in base64, or null (and a toast) when it is above the upload limit. */
function useFileReader() {
  const { t } = useI18n()
  return async (file: File): Promise<string | null> => {
    if (file.size > MAX_UPLOAD_BYTES) {
      toast.error(t('api.body.fileTooLarge', { size: formatBytes(file.size), max: formatBytes(MAX_UPLOAD_BYTES) }))
      return null
    }
    return readFileBase64(file)
  }
}

function BinaryBody({ body, onChange, readOnly }: { body: Extract<ApiBody, { mode: 'binary' }>; onChange: (b: ApiBody) => void; readOnly: boolean }) {
  const { t } = useI18n()
  const read = useFileReader()
  const input = useRef<HTMLInputElement>(null)
  const [over, setOver] = useState(false)
  const take = async (file: File | undefined) => {
    if (!file || readOnly) return
    const b64 = await read(file)
    if (b64 === null) return
    onChange({ mode: 'binary', fileName: file.name, fileBase64: b64, ...(file.type ? { contentType: file.type } : {}) })
  }
  const hasFile = !!(body.fileName || body.fileBase64)
  return (
    <div className="flex flex-col gap-2">
      <input ref={input} type="file" className="hidden" disabled={readOnly} onChange={(e) => { void take(e.target.files?.[0]); e.target.value = '' }} />
      <button
        type="button"
        disabled={readOnly}
        onClick={() => input.current?.click()}
        onDragOver={(e) => { if (readOnly) return; e.preventDefault(); setOver(true) }}
        onDragLeave={() => setOver(false)}
        onDrop={(e) => { e.preventDefault(); setOver(false); void take(e.dataTransfer.files[0]) }}
        className={cn(
          'flex flex-col items-center justify-center gap-1.5 rounded-md border border-dashed border-border px-4 py-6 text-xs text-text-muted transition-colors',
          !readOnly && 'hover:border-primary hover:text-foreground',
          over && 'border-primary bg-primary/5 text-foreground',
        )}
      >
        <FileUp className="h-5 w-5" />
        {t('api.body.binaryDrop')}
        <span className="text-[11px] opacity-75">{t('api.body.binaryHint')}</span>
      </button>
      {hasFile && (
        <div className="flex items-center gap-3 rounded-md border border-border px-3 py-2 text-xs">
          <FileUp className="h-4 w-4 shrink-0 text-text-muted" />
          <div className="min-w-0 flex-1">
            <div className="truncate font-medium">{body.fileName || 'file'}</div>
            <div className="text-[11px] text-text-muted">
              {body.fileBase64 ? formatBytes(base64Size(body.fileBase64)) : t('api.body.binaryMissing')}
              {' · '}{body.contentType || 'application/octet-stream'}
            </div>
          </div>
          {!readOnly && (
            <>
              <Button variant="ghost" size="sm" className="h-6 px-2 text-[11px]" onClick={() => input.current?.click()}>{t('api.body.binaryReplace')}</Button>
              <Tip label={t('api.body.binaryRemove')}>
                <Button aria-label={t('api.body.binaryRemove')} variant="ghost" size="sm" className="h-6 px-1.5 text-text-muted hover:text-destructive" onClick={() => onChange({ mode: 'binary' })}>
                  <Trash2 className="h-3 w-3" />
                </Button>
              </Tip>
            </>
          )}
        </div>
      )}
    </div>
  )
}

function MultipartTable({ fields, onChange, readOnly }: { fields: MultipartField[]; onChange: (f: MultipartField[]) => void; readOnly: boolean }) {
  const { t } = useI18n()
  const read = useFileReader()
  const set = (i: number, patch: Partial<MultipartField>) => onChange(fields.map((f, j) => (j === i ? { ...f, ...patch } : f)))
  return (
    <div className="rounded-md border border-border">
      <GridHead>
        <span className="w-8" />
        <span className="flex-1 px-2 py-1">{t('api.kv.name')}</span>
        <span className="w-20 px-2 py-1 border-l border-border">{t('api.body.fieldType')}</span>
        <span className="flex-[2] px-2 py-1 border-l border-border">{t('api.kv.value')}</span>
        <span className="w-8" />
      </GridHead>
      {fields.map((f, i) => (
        <div key={i} className={cn('group flex items-center border-b border-border last:border-b-0', !f.enabled && 'opacity-60')}>
          <span className="flex w-8 justify-center"><Checkbox className="h-3.5 w-3.5" checked={f.enabled} disabled={readOnly} onCheckedChange={(v) => set(i, { enabled: v === true })} /></span>
          <input className={cn(cellInput, 'flex-1')} value={f.name} disabled={readOnly} onChange={(e) => set(i, { name: e.target.value })} />
          <Select className="h-7 w-20 rounded-none border-0 border-l border-border bg-transparent px-1.5 text-xs" value={f.type} disabled={readOnly} onValueChange={(v) => set(i, { type: v as 'text' | 'file' })}>
            <option value="text">{t('api.body.fieldText')}</option>
            <option value="file">{t('api.body.fieldFile')}</option>
          </Select>
          {f.type === 'file' ? (
            <label className={cn('flex h-7 flex-[2] cursor-pointer items-center gap-1.5 border-l border-border px-2 text-xs text-text-muted hover:text-foreground', readOnly && 'pointer-events-none')}>
              <Upload className="h-3 w-3" />
              <span className="truncate">{f.fileName || t('api.body.pickFile')}</span>
              <input
                type="file" className="hidden" disabled={readOnly}
                onChange={async (e) => {
                  const file = e.target.files?.[0]
                  if (!file) return
                  const b64 = await read(file)
                  if (b64 === null) return
                  set(i, { fileName: file.name, fileBase64: b64, ...(file.type ? { contentType: file.type } : {}) })
                }}
              />
            </label>
          ) : (
            <input className={cn(cellInput, 'flex-[2] border-l border-border')} value={f.value} disabled={readOnly} onChange={(e) => set(i, { value: e.target.value })} />
          )}
          <span className="flex w-8 justify-center">
            {!readOnly && <button className="rounded p-0.5 text-text-muted opacity-0 hover:text-destructive group-hover:opacity-100" onClick={() => onChange(fields.filter((_, j) => j !== i))}><Trash2 className="h-3 w-3" /></button>}
          </span>
        </div>
      ))}
      {!readOnly && (
        <button className="flex w-full items-center gap-1 px-2 py-1 text-[11px] text-text-muted hover:bg-surface-raised hover:text-foreground" onClick={() => onChange([...fields, { name: '', value: '', enabled: true, type: 'text' }])}>
          <Plus className="h-3 w-3" />{t('api.kv.add')}
        </button>
      )}
    </div>
  )
}

export function BodyPanel({ spec, patch, readOnly }: { spec: ApiRequestSpec; patch: Patch; readOnly: boolean }) {
  const { t } = useI18n()
  const body = spec.body
  const formatJson = () => {
    if (body.mode !== 'json') return
    try { patch({ body: { mode: 'json', content: JSON.stringify(JSON.parse(body.content), null, 2) } }) } catch { /* invalid JSON stays as typed */ }
  }
  return (
    <div className="flex h-full flex-col gap-2">
      <div className="flex items-center gap-2">
        <Select className={selectClass} value={body.mode} disabled={readOnly} onValueChange={(v) => patch({ body: convertBody(body, v as ApiBodyMode) })}>
          {BODY_MODES.map((m) => <option key={m} value={m}>{t(`api.body.mode.${m}` as TranslationKey)}</option>)}
        </Select>
        {body.mode === 'json' && !readOnly && (
          <Button variant="ghost" size="sm" className="h-7 gap-1 text-xs" onClick={formatJson}><Wand2 className="h-3 w-3" />{t('api.body.format')}</Button>
        )}
      </div>
      {body.mode === 'none' && <p className="text-xs text-text-muted">{t('api.body.none')}</p>}
      {(body.mode === 'json' || body.mode === 'text' || body.mode === 'xml') && (
        <CodeEditor
          className="flex-1"
          value={body.content}
          language={body.mode === 'json' ? 'json' : 'text'}
          readOnly={readOnly}
          onChange={(content) => patch({ body: { mode: body.mode, content } })}
        />
      )}
      {body.mode === 'form' && <KvTable rows={body.fields} readOnly={readOnly} onChange={(fields) => patch({ body: { mode: 'form', fields } })} />}
      {body.mode === 'multipart' && <MultipartTable fields={body.fields} readOnly={readOnly} onChange={(fields) => patch({ body: { mode: 'multipart', fields } })} />}
      {body.mode === 'binary' && <BinaryBody body={body} readOnly={readOnly} onChange={(b) => patch({ body: b })} />}
      {body.mode === 'graphql' && (
        <div className="flex min-h-0 flex-1 flex-col gap-1">
          <Label>{t('api.body.query')}</Label>
          <CodeEditor className="flex-[2]" value={body.query} language="text" readOnly={readOnly} onChange={(query) => patch({ body: { ...body, query } })} />
          <Label>{t('api.body.variables')}</Label>
          <CodeEditor className="flex-1" value={body.variables} language="json" readOnly={readOnly} onChange={(variables) => patch({ body: { ...body, variables } })} />
        </div>
      )}
    </div>
  )
}

// ── Auth ────────────────────────────────────────

/** A credential: hidden by default, revealable only by someone allowed to edit it. */
function SecretVarInput({ value, onChange, vars, readOnly }: { value: string; onChange: (v: string) => void; vars: Record<string, string>; readOnly: boolean }) {
  const { t } = useI18n()
  const [shown, setShown] = useState(false)
  const label = shown ? t('api.secret.hide') : t('api.secret.show')
  return (
    <div className="flex min-w-0 items-center gap-1">
      <VarInput className="h-7" value={value} vars={vars} readOnly={readOnly} masked={!shown} onChange={onChange} />
      {!readOnly && (
        <Tip label={label}>
          <Button type="button" variant="ghost" size="icon" className="h-7 w-7 shrink-0 text-text-muted" aria-label={label} aria-pressed={shown} onClick={() => setShown(!shown)}>
            {shown ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
          </Button>
        </Tip>
      )}
    </div>
  )
}

export function AuthEditor({ auth, onChange, readOnly, allowInherit, vars }: {
  auth: ApiAuth
  onChange: (a: ApiAuth) => void
  readOnly: boolean
  allowInherit: boolean
  vars: Record<string, string>
}) {
  const { t } = useI18n()
  const types: ApiAuth['type'][] = allowInherit ? ['inherit', 'none', 'bearer', 'basic', 'apikey'] : ['none', 'bearer', 'basic', 'apikey']
  const change = (type: ApiAuth['type']) => {
    switch (type) {
      case 'inherit': return onChange({ type: 'inherit' })
      case 'none': return onChange({ type: 'none' })
      case 'bearer': return onChange({ type: 'bearer', token: '' })
      case 'basic': return onChange({ type: 'basic', username: '', password: '' })
      case 'apikey': return onChange({ type: 'apikey', key: '', value: '', in: 'header' })
    }
  }
  const row = (label: string, input: ReactNode) => (
    <div className="grid grid-cols-[120px_1fr] items-center gap-2"><Label>{label}</Label>{input}</div>
  )
  return (
    <div className="flex max-w-xl flex-col gap-2">
      {row(t('api.auth.type'), (
        <Select className={selectClass} value={auth.type} disabled={readOnly} onValueChange={(v) => change(v as ApiAuth['type'])}>
          {types.map((ty) => <option key={ty} value={ty}>{t(`api.auth.${ty}` as TranslationKey)}</option>)}
        </Select>
      ))}
      {auth.type === 'inherit' && <p className="text-xs text-text-muted">{t('api.auth.inheritHint')}</p>}
      {auth.type === 'bearer' && row(t('api.auth.token'), <SecretVarInput value={auth.token} vars={vars} readOnly={readOnly} onChange={(token) => onChange({ ...auth, token })} />)}
      {auth.type === 'basic' && (
        <>
          {row(t('api.auth.username'), <VarInput className="h-7" value={auth.username} vars={vars} readOnly={readOnly} onChange={(username) => onChange({ ...auth, username })} />)}
          {row(t('api.auth.password'), <SecretVarInput value={auth.password} vars={vars} readOnly={readOnly} onChange={(password) => onChange({ ...auth, password })} />)}
        </>
      )}
      {auth.type === 'apikey' && (
        <>
          {row(t('api.auth.key'), <VarInput className="h-7" value={auth.key} vars={vars} readOnly={readOnly} onChange={(key) => onChange({ ...auth, key })} />)}
          {row(t('api.auth.value'), <SecretVarInput value={auth.value} vars={vars} readOnly={readOnly} onChange={(value) => onChange({ ...auth, value })} />)}
          {row(t('api.auth.in'), (
            <Select className={selectClass} value={auth.in} disabled={readOnly} onValueChange={(v) => onChange({ ...auth, in: v as 'header' | 'query' })}>
              <option value="header">{t('api.auth.inHeader')}</option>
              <option value="query">{t('api.auth.inQuery')}</option>
            </Select>
          ))}
        </>
      )}
    </div>
  )
}

// ── Vars, scripts, asserts, docs ────────────────

export function VarsPanel({ spec, patch, readOnly }: { spec: ApiRequestSpec; patch: Patch; readOnly: boolean }) {
  const { t } = useI18n()
  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-col gap-1">
        <Label>{t('api.vars.pre')}</Label>
        <p className="text-[11px] text-text-muted">{t('api.vars.preHint')}</p>
        <KvTable rows={spec.vars.pre} readOnly={readOnly} bulk={false} onChange={(pre) => patch({ vars: { ...spec.vars, pre } })} />
      </div>
      <div className="flex flex-col gap-1">
        <Label>{t('api.vars.post')}</Label>
        <p className="text-[11px] text-text-muted">{t('api.vars.postHint')}</p>
        <KvTable rows={spec.vars.post} readOnly={readOnly} bulk={false} valuePlaceholder="res.body.id" onChange={(post) => patch({ vars: { ...spec.vars, post } })} />
      </div>
    </div>
  )
}

export function ScriptEditors({ script, onChange, readOnly }: { script: { pre: string; post: string }; onChange: (s: { pre: string; post: string }) => void; readOnly: boolean }) {
  const { t } = useI18n()
  return (
    <div className="flex h-full min-h-[240px] flex-col gap-1">
      <Label>{t('api.script.pre')}</Label>
      <CodeEditor className="flex-1" value={script.pre} readOnly={readOnly} placeholder="dblumi.request.setHeader('X-Trace', dblumi.vars.get('trace'))" onChange={(pre) => onChange({ ...script, pre })} />
      <Label>{t('api.script.post')}</Label>
      <CodeEditor className="flex-1" value={script.post} readOnly={readOnly} placeholder="dblumi.vars.set('token', dblumi.response.body.token)" onChange={(post) => onChange({ ...script, post })} />
    </div>
  )
}

export function TestsEditor({ value, onChange, readOnly }: { value: string; onChange: (v: string) => void; readOnly: boolean }) {
  return (
    <CodeEditor
      className="h-full min-h-[200px]"
      value={value}
      readOnly={readOnly}
      placeholder={"test('status 200', () => {\n  expect(res.status).to.equal(200)\n})"}
      onChange={onChange}
    />
  )
}

export function AssertPanel({ asserts, onChange, readOnly }: { asserts: ApiAssert[]; onChange: (a: ApiAssert[]) => void; readOnly: boolean }) {
  const { t } = useI18n()
  const set = (i: number, patch: Partial<ApiAssert>) => onChange(asserts.map((a, j) => (j === i ? { ...a, ...patch } : a)))
  return (
    <div className="flex flex-col gap-1">
      <p className="text-[11px] text-text-muted">{t('api.assert.hint')}</p>
      <div className="rounded-md border border-border">
        <GridHead>
          <span className="w-8" />
          <span className="flex-[2] px-2 py-1">{t('api.assert.expr')}</span>
          <span className="w-32 px-2 py-1 border-l border-border">{t('api.assert.op')}</span>
          <span className="flex-[2] px-2 py-1 border-l border-border">{t('api.kv.value')}</span>
          <span className="w-8" />
        </GridHead>
        {asserts.map((a, i) => (
          <div key={i} className={cn('group flex items-center border-b border-border last:border-b-0', !a.enabled && 'opacity-60')}>
            <span className="flex w-8 justify-center"><Checkbox className="h-3.5 w-3.5" checked={a.enabled} disabled={readOnly} onCheckedChange={(v) => set(i, { enabled: v === true })} /></span>
            <input className={cn(cellInput, 'flex-[2]')} value={a.expr} disabled={readOnly} placeholder="res.status" onChange={(e) => set(i, { expr: e.target.value })} />
            <Select className="h-7 w-32 rounded-none border-0 border-l border-border bg-transparent px-1.5 text-xs" value={a.op} disabled={readOnly} onValueChange={(v) => set(i, { op: v as AssertOp })}>
              {ASSERT_OPS.map((op) => <option key={op} value={op}>{op}</option>)}
            </Select>
            <input
              className={cn(cellInput, 'flex-[2] border-l border-border')}
              value={a.value}
              disabled={readOnly || UNARY_ASSERT_OPS.includes(a.op)}
              placeholder={UNARY_ASSERT_OPS.includes(a.op) ? '' : '200'}
              onChange={(e) => set(i, { value: e.target.value })}
            />
            <span className="flex w-8 justify-center">
              {!readOnly && <button className="rounded p-0.5 text-text-muted opacity-0 hover:text-destructive group-hover:opacity-100" onClick={() => onChange(asserts.filter((_, j) => j !== i))}><Trash2 className="h-3 w-3" /></button>}
            </span>
          </div>
        ))}
        {!readOnly && (
          <button className="flex w-full items-center gap-1 px-2 py-1 text-[11px] text-text-muted hover:bg-surface-raised hover:text-foreground" onClick={() => onChange([...asserts, { expr: 'res.status', op: 'eq', value: '200', enabled: true }])}>
            <Plus className="h-3 w-3" />{t('api.kv.add')}
          </button>
        )}
      </div>
    </div>
  )
}

export function DocsEditor({ value, onChange, readOnly }: { value: string; onChange: (v: string) => void; readOnly: boolean }) {
  const { t } = useI18n()
  const [preview, setPreview] = useState(readOnly)
  return (
    <div className="flex h-full min-h-[200px] flex-col gap-1">
      {!readOnly && (
        <div className="flex justify-end">
          <Button variant="ghost" size="sm" className="h-6 px-2 text-[11px]" onClick={() => setPreview(!preview)}>
            {preview ? t('api.docs.edit') : t('api.docs.preview')}
          </Button>
        </div>
      )}
      {preview ? (
        <div className="flex-1 overflow-auto whitespace-pre-wrap rounded-md border border-border p-3 text-xs">{value || <span className="text-text-muted">{t('api.docs.empty')}</span>}</div>
      ) : (
        <textarea
          value={value}
          onChange={(e) => onChange(e.target.value)}
          placeholder={t('api.docs.placeholder')}
          className="flex-1 rounded-md border border-border bg-background p-2 font-mono text-xs outline-none focus:ring-1 focus:ring-ring"
        />
      )}
    </div>
  )
}

export function SettingsPanel({ spec, patch, readOnly }: { spec: ApiRequestSpec; patch: Patch; readOnly: boolean }) {
  const { t } = useI18n()
  const s = spec.settings
  return (
    <div className="flex max-w-md flex-col gap-3">
      <div className="grid grid-cols-[180px_1fr] items-center gap-2">
        <Label>{t('api.settings.timeout')}</Label>
        <Input
          type="number" min={1} max={300000} className="h-7 w-32 text-xs" disabled={readOnly}
          value={s.timeoutMs ?? ''}
          placeholder={t('api.settings.inherit')}
          onChange={(e) => {
            const n = Number(e.target.value)
            const { timeoutMs: _drop, ...rest } = s
            patch({ settings: e.target.value && n > 0 ? { ...rest, timeoutMs: Math.round(n) } : rest })
          }}
        />
      </div>
      <div className="grid grid-cols-[180px_1fr] items-center gap-2">
        <Label>{t('api.settings.followRedirects')}</Label>
        <Select
          className={cn(selectClass, 'w-32')} disabled={readOnly}
          value={s.followRedirects === undefined ? '' : String(s.followRedirects)}
          onValueChange={(v) => {
            const { followRedirects: _drop, ...rest } = s
            patch({ settings: v === '' ? rest : { ...rest, followRedirects: v === 'true' } })
          }}
        >
          <option value="">{t('api.settings.inherit')}</option>
          <option value="true">{t('api.settings.yes')}</option>
          <option value="false">{t('api.settings.no')}</option>
        </Select>
      </div>
    </div>
  )
}

export function HeadersPanel({ rows, onChange, readOnly }: { rows: KV[]; onChange: (rows: KV[]) => void; readOnly: boolean }) {
  return <KvTable rows={rows} readOnly={readOnly} onChange={onChange} headers namePlaceholder="Content-Type" valuePlaceholder="application/json" />
}
