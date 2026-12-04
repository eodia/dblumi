import { useEffect, useMemo, useState } from 'react'
import { CheckCircle2, Copy, Download, FileQuestion, Loader2, Send, XCircle } from 'lucide-react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { useI18n } from '@/i18n'
import { cn, copyText } from '@/lib/utils'
import { base64ToBytes, downloadName, headBytes, hexDump, previewKind } from '@/lib/api-client/binary'
import type { SendResult } from '@/lib/api-client/types'
import { CodeEditor } from './CodeEditor'
import { formatBytes, statusClass } from './common'
import type { RunOutcome } from './run'
import { Tip } from '@/components/ui/tooltip'
import { Segmented } from '@/components/ui/segmented'

type RespTab = 'body' | 'headers' | 'tests' | 'timeline' | 'table'

function prettyBody(body: string | undefined, contentType: string | undefined): { text: string; json: boolean; parsed: unknown } {
  const raw = body ?? ''
  const looksJson = /json/i.test(contentType ?? '') || /^\s*[[{]/.test(raw)
  if (looksJson) {
    try {
      const parsed: unknown = JSON.parse(raw)
      return { text: JSON.stringify(parsed, null, 2), json: true, parsed }
    } catch { /* not JSON after all */ }
  }
  return { text: raw, json: false, parsed: undefined }
}

function isRowArray(x: unknown): x is Record<string, unknown>[] {
  return Array.isArray(x) && x.length > 0 && x.every((r) => typeof r === 'object' && r !== null && !Array.isArray(r))
}

function cellText(v: unknown): string {
  if (v === null || v === undefined) return ''
  return typeof v === 'object' ? JSON.stringify(v) : String(v)
}

function downloadBlob(blob: Blob, name: string) {
  const url = URL.createObjectURL(blob)
  const a = document.createElement('a')
  a.href = url
  a.download = name
  a.click()
  setTimeout(() => URL.revokeObjectURL(url), 1000)
}

function resultBlob(r: SendResult): Blob {
  return r.bodyBase64 !== undefined
    ? new Blob([base64ToBytes(r.bodyBase64)], { type: r.contentType ?? 'application/octet-stream' })
    : new Blob([r.body ?? ''], { type: r.contentType ?? 'text/plain' })
}

/** A blob URL of the binary body, revoked when the response changes. */
function useBlobUrl(result: SendResult | null, enabled: boolean): string | null {
  const [url, setUrl] = useState<string | null>(null)
  useEffect(() => {
    if (!enabled || !result || result.bodyBase64 === undefined) { setUrl(null); return }
    const u = URL.createObjectURL(resultBlob(result))
    setUrl(u)
    return () => URL.revokeObjectURL(u)
  }, [result, enabled])
  return url
}

function BinaryCard({ result, onDownload }: { result: SendResult; onDownload: () => void }) {
  const { t } = useI18n()
  const dump = useMemo(() => (result.bodyBase64 ? hexDump(headBytes(result.bodyBase64, 512)) : ''), [result])
  const row = (label: string, value: string) => (
    <div className="grid grid-cols-[80px_1fr] gap-2"><span className="text-text-muted">{label}</span><span className="break-all font-mono">{value}</span></div>
  )
  return (
    <div className="flex flex-col gap-3 p-1 text-xs">
      <div className="flex items-start gap-3 rounded-md border border-border p-3">
        <FileQuestion className="h-8 w-8 shrink-0 text-text-muted" />
        <div className="flex min-w-0 flex-1 flex-col gap-1">
          <span className="font-medium">{t('api.resp.binary')}</span>
          {row(t('api.resp.type'), result.contentType || 'application/octet-stream')}
          {row(t('api.resp.size'), formatBytes(result.sizeBytes))}
          {row(t('api.resp.fileName'), downloadName(result))}
          {result.bodyBase64 === undefined && <p className="text-amber-500">{t('api.resp.binaryTooLarge')}</p>}
        </div>
        {result.bodyBase64 !== undefined && (
          <Button variant="outline" size="sm" className="h-7 shrink-0 gap-1 text-xs" onClick={onDownload}><Download className="h-3 w-3" />{t('api.resp.download')}</Button>
        )}
      </div>
      {dump && (
        <div className="flex flex-col gap-1">
          <span className="text-[11px] font-medium text-text-muted">{t('api.resp.firstBytes')}</span>
          <pre className="overflow-auto rounded-md bg-surface-raised p-2 font-mono text-[11px] leading-relaxed">{dump}</pre>
        </div>
      )}
    </div>
  )
}

export function ApiResponsePanel({ outcome, loading, onCancel }: { outcome: RunOutcome | null; loading: boolean; onCancel: () => void }) {
  const { t } = useI18n()
  const [tab, setTab] = useState<RespTab>('body')
  const [raw, setRaw] = useState(false)
  const result = outcome?.result ?? null
  const body = useMemo(() => prettyBody(result?.body, result?.contentType), [result])
  const rows = body.json && isRowArray(body.parsed) ? body.parsed : null
  const columns = useMemo(() => {
    if (!rows) return []
    const cols: string[] = []
    for (const r of rows.slice(0, 200)) for (const k of Object.keys(r)) if (!cols.includes(k)) cols.push(k)
    return cols
  }, [rows])
  const kind = result && !result.error ? previewKind(result) : 'text'
  const blobUrl = useBlobUrl(result, kind === 'pdf' || kind === 'audio' || kind === 'video')
  const [htmlSource, setHtmlSource] = useState(false)

  if (loading) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 text-xs text-text-muted">
        <Loader2 className="h-5 w-5 animate-spin text-primary" />
        {t('api.resp.sending')}
        <Button variant="outline" size="sm" className="h-7 text-xs" onClick={onCancel}>{t('api.resp.cancel')}</Button>
      </div>
    )
  }
  if (!outcome) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-2 text-xs text-text-muted">
        <Send className="h-5 w-5 opacity-50" />
        {t('api.resp.empty')}
      </div>
    )
  }

  const passed = outcome.tests.filter((x) => x.passed).length
  const failed = outcome.tests.length - passed
  const binary = !!result && (result.bodyBase64 !== undefined || !!result.binary)
  const tabs: { id: RespTab; label: string }[] = [
    { id: 'body', label: t('api.resp.body') },
    { id: 'headers', label: `${t('api.resp.headers')}${result?.headers?.length ? ` (${result.headers.length})` : ''}` },
    { id: 'tests', label: `${t('api.resp.tests')}${outcome.tests.length || outcome.errors.length ? ` (${passed}/${outcome.tests.length})` : ''}` },
    { id: 'timeline', label: t('api.resp.timeline') },
    ...(rows ? [{ id: 'table' as const, label: t('api.resp.table') }] : []),
  ]
  const current = tab === 'table' && !rows ? 'body' : tab

  const copyBody = async () => {
    if (binary) {
      if (result?.bodyBase64 === undefined) return
      await copyText(result.bodyBase64)
    } else {
      await copyText(raw || !body.json ? result?.body ?? '' : body.text)
    }
    toast.success(t('api.resp.copied'))
  }
  const saveBody = () => {
    if (!result) return
    downloadBlob(resultBlob(result), downloadName(result))
  }
  const copyLabel = binary ? t('api.resp.copyBase64') : t('api.resp.copy')
  const canSave = !binary || result?.bodyBase64 !== undefined

  const renderBody = (r: SendResult) => {
    switch (kind) {
      case 'image':
        return (
          <img
            src={r.bodyBase64 !== undefined ? `data:${r.contentType};base64,${r.bodyBase64}` : `data:image/svg+xml;charset=utf-8,${encodeURIComponent(r.body ?? '')}`}
            alt=""
            className="max-h-full max-w-full object-contain"
          />
        )
      case 'pdf':
        return blobUrl ? <iframe src={blobUrl} title={downloadName(r)} className="h-full w-full rounded-md border border-border bg-white" /> : null
      case 'audio':
        return blobUrl ? <audio src={blobUrl} controls className="w-full" /> : null
      case 'video':
        return blobUrl ? <video src={blobUrl} controls className="max-h-full max-w-full" /> : null
      case 'binary':
        return <BinaryCard result={r} onDownload={saveBody} />
      case 'html':
        if (!htmlSource) return <iframe sandbox="" srcDoc={r.body ?? ''} title="HTML" className="h-full w-full rounded-md border border-border bg-white" />
        return <CodeEditor className="h-full" readOnly wrap language="text" value={r.body ?? ''} />
      default:
        return (
          <CodeEditor
            className="h-full"
            readOnly
            wrap={!body.json || raw}
            language={body.json && !raw ? 'json' : 'text'}
            value={raw ? r.body ?? '' : body.text}
          />
        )
    }
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex flex-wrap items-center gap-2 border-b border-border px-3 py-1.5 text-xs">
        {result?.error || !result ? (
          <span className={cn('rounded px-1.5 py-0.5 font-semibold', statusClass(null, 'x'))}>{t('api.resp.error')}</span>
        ) : (
          <span className={cn('rounded px-1.5 py-0.5 font-mono font-semibold', statusClass(result.status))}>{result.status} {result.statusText}</span>
        )}
        {result && <span className="text-text-muted">{result.durationMs} ms</span>}
        {result && <span className="text-text-muted">{formatBytes(result.sizeBytes)}</span>}
        {result?.truncated && <span className="text-amber-500">{t('api.resp.truncated')}</span>}
        {outcome.tests.length > 0 && (
          <span className={cn('ml-1', failed ? 'text-destructive' : 'text-emerald-500')}>{t('api.resp.testsSummary', { passed, total: outcome.tests.length })}</span>
        )}
        <div className="flex-1" />
        {result && !result.error && (
          <>
            <Tip label={copyLabel}><Button aria-label={copyLabel} variant="ghost" size="sm" className="h-6 gap-1 px-2 text-[11px]" disabled={!canSave} onClick={() => void copyBody()}><Copy className="h-3 w-3" /></Button></Tip>
            <Tip label={t('api.resp.save')}><Button aria-label={t('api.resp.save')} variant="ghost" size="sm" className="h-6 gap-1 px-2 text-[11px]" disabled={!canSave} onClick={saveBody}><Download className="h-3 w-3" /></Button></Tip>
          </>
        )}
      </div>
      {(result?.error || !result) && (
        <p className="border-b border-border bg-destructive/10 px-3 py-2 text-xs text-destructive">{result?.error ?? outcome.errors[0] ?? t('api.resp.error')}</p>
      )}
      <div
        className="flex items-center gap-2 overflow-x-auto border-b border-border px-2 py-1.5 [scrollbar-width:none]"
        onWheel={(e) => { if (e.deltaY !== 0) e.currentTarget.scrollLeft += e.deltaY }}
      >
        <Segmented value={current} onChange={setTab} items={tabs.map((x) => ({ value: x.id, label: x.label }))} />
        <div className="flex-1" />
        {current === 'body' && body.json && kind === 'text' && (
          <Segmented size="xs" value={raw ? 'raw' : 'pretty'} onChange={(v) => setRaw(v === 'raw')} items={[{ value: 'pretty', label: t('api.resp.pretty') }, { value: 'raw', label: t('api.resp.raw') }]} />
        )}
        {current === 'body' && kind === 'html' && (
          <Segmented size="xs" value={htmlSource ? 'source' : 'preview'} onChange={(v) => setHtmlSource(v === 'source')} items={[{ value: 'preview', label: t('api.resp.preview') }, { value: 'source', label: t('api.resp.source') }]} />
        )}
      </div>
      <div className="min-h-0 flex-1 overflow-auto p-2">
        {current === 'body' && result && renderBody(result)}
        {current === 'headers' && (
          <table className="w-full text-xs">
            <tbody>
              {(result?.headers ?? []).map(([k, v], i) => (
                <tr key={i} className="border-b border-border">
                  <td className="w-1/3 py-1 pr-2 align-top font-mono font-medium">{k}</td>
                  <td className="break-all py-1 font-mono text-text-muted">{v}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        {current === 'tests' && (
          <div className="flex flex-col gap-1 text-xs">
            {outcome.tests.length === 0 && outcome.errors.length === 0 && <p className="text-text-muted">{t('api.resp.noTests')}</p>}
            {outcome.errors.map((e, i) => (
              <div key={`e${i}`} className="flex items-start gap-1.5 text-destructive"><XCircle className="mt-0.5 h-3.5 w-3.5 shrink-0" />{t('api.resp.scriptError')} {e}</div>
            ))}
            {outcome.tests.map((x, i) => (
              <div key={i} className="flex items-start gap-1.5">
                {x.passed ? <CheckCircle2 className="mt-0.5 h-3.5 w-3.5 shrink-0 text-emerald-500" /> : <XCircle className="mt-0.5 h-3.5 w-3.5 shrink-0 text-destructive" />}
                <span>{x.name}{x.error && <span className="text-destructive"> — {x.error}</span>}</span>
              </div>
            ))}
            {outcome.logs.length > 0 && (
              <>
                <p className="mt-2 font-medium text-text-muted">{t('api.resp.logs')}</p>
                <pre className="whitespace-pre-wrap rounded-md bg-surface-raised p-2 font-mono text-[11px]">{outcome.logs.join('\n')}</pre>
              </>
            )}
          </div>
        )}
        {current === 'timeline' && result && (
          <div className="flex flex-col gap-2 font-mono text-[11px]">
            <div><span className="font-bold">{result.request.method}</span> <span className="break-all">{result.request.url}</span></div>
            <div>
              {result.request.headers.map(([k, v], i) => (
                <div key={i} className="break-all"><span className="text-text-muted">{k}:</span> {v}</div>
              ))}
            </div>
            {result.request.body && <pre className="whitespace-pre-wrap rounded-md bg-surface-raised p-2">{result.request.body}</pre>}
            {!result.error && <div className="border-t border-border pt-2"><span className={cn('rounded px-1', statusClass(result.status))}>{result.status} {result.statusText}</span> · {result.durationMs} ms · {formatBytes(result.sizeBytes)}</div>}
          </div>
        )}
        {current === 'table' && rows && (
          <div className="overflow-auto">
            <table className="text-xs">
              <thead className="sticky top-0 bg-surface-raised">
                <tr>{columns.map((c) => <th key={c} className="whitespace-nowrap border border-border px-2 py-1 text-left font-medium">{c}</th>)}</tr>
              </thead>
              <tbody>
                {rows.slice(0, 1000).map((r, i) => (
                  <tr key={i}>{columns.map((c) => <Tip key={c} label={cellText(r[c])}><td className="max-w-[320px] truncate whitespace-nowrap border border-border px-2 py-0.5 font-mono">{cellText(r[c])}</td></Tip>)}</tr>
                ))}
              </tbody>
            </table>
            {rows.length > 1000 && <p className="mt-1 text-[11px] text-text-muted">{t('api.resp.tableLimited', { count: 1000 })}</p>}
          </div>
        )}
      </div>
    </div>
  )
}
