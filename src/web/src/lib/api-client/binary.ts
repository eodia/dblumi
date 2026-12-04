// Binary bodies of the API client: mode conversions, response previews, downloads, hex dumps.

import type { ApiBody, ApiBodyMode, MultipartField, SendResult } from './types'

type FileBody = { fileName?: string; fileBase64?: string; contentType?: string }

function fileOf(src: FileBody): FileBody {
  const out: FileBody = {}
  if (src.fileName) out.fileName = src.fileName
  if (src.fileBase64) out.fileBase64 = src.fileBase64
  if (src.contentType) out.contentType = src.contentType
  return out
}

/** The body in another mode, keeping what fits: the text, the fields, or a file (binary ↔ a multipart file field). */
export function convertBody(body: ApiBody, mode: ApiBodyMode): ApiBody {
  if (body.mode === mode) return body
  const text = body.mode === 'json' || body.mode === 'text' || body.mode === 'xml' ? body.content : ''
  const fields = body.mode === 'form' ? body.fields
    : body.mode === 'multipart' ? body.fields.filter((f) => f.type !== 'file').map((f) => ({ name: f.name, value: f.value, enabled: f.enabled }))
      : []
  switch (mode) {
    case 'none': return { mode: 'none' }
    case 'json': case 'text': case 'xml': return { mode, content: text }
    case 'form': return { mode: 'form', fields }
    case 'multipart': {
      const out: MultipartField[] = fields.map((f) => ({ ...f, type: 'text' as const }))
      if (body.mode === 'binary' && (body.fileName || body.fileBase64)) out.push({ name: 'file', value: '', enabled: true, type: 'file', ...fileOf(body) })
      return { mode: 'multipart', fields: out }
    }
    case 'graphql': return { mode: 'graphql', query: '', variables: '' }
    case 'binary': {
      const file = body.mode === 'multipart' ? body.fields.find((f) => f.enabled && f.type === 'file') : undefined
      return { mode: 'binary', ...(file ? fileOf(file) : {}) }
    }
  }
}

export type PreviewKind = 'image' | 'pdf' | 'html' | 'audio' | 'video' | 'binary' | 'text'

function mime(contentType: string | undefined): string {
  return (contentType ?? '').split(';')[0]!.trim().toLowerCase()
}

/** How a response body is shown. */
export function previewKind(r: Pick<SendResult, 'bodyBase64' | 'binary' | 'contentType'>): PreviewKind {
  const ct = mime(r.contentType)
  if (r.bodyBase64 === undefined && !r.binary) {
    if (ct === 'image/svg+xml') return 'image'
    return ct === 'text/html' || ct === 'application/xhtml+xml' ? 'html' : 'text'
  }
  if (r.bodyBase64 === undefined) return 'binary'
  if (ct.startsWith('image/')) return 'image'
  if (ct === 'application/pdf') return 'pdf'
  if (ct.startsWith('audio/')) return 'audio'
  if (ct.startsWith('video/')) return 'video'
  return 'binary'
}

const EXTENSIONS: Record<string, string> = {
  'application/json': 'json',
  'application/xml': 'xml',
  'text/xml': 'xml',
  'text/html': 'html',
  'text/csv': 'csv',
  'text/plain': 'txt',
  'text/css': 'css',
  'text/javascript': 'js',
  'application/javascript': 'js',
  'application/x-yaml': 'yaml',
  'application/yaml': 'yaml',
  'application/pdf': 'pdf',
  'application/zip': 'zip',
  'application/x-zip-compressed': 'zip',
  'application/gzip': 'gz',
  'application/x-gzip': 'gz',
  'application/x-tar': 'tar',
  'application/x-7z-compressed': '7z',
  'application/vnd.ms-excel': 'xls',
  'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet': 'xlsx',
  'application/msword': 'doc',
  'application/vnd.openxmlformats-officedocument.wordprocessingml.document': 'docx',
  'application/vnd.openxmlformats-officedocument.presentationml.presentation': 'pptx',
  'application/vnd.oasis.opendocument.spreadsheet': 'ods',
  'application/vnd.oasis.opendocument.text': 'odt',
  'application/octet-stream': 'bin',
  'image/png': 'png',
  'image/jpeg': 'jpg',
  'image/gif': 'gif',
  'image/webp': 'webp',
  'image/svg+xml': 'svg',
  'image/x-icon': 'ico',
  'image/vnd.microsoft.icon': 'ico',
  'image/bmp': 'bmp',
  'image/tiff': 'tiff',
  'audio/mpeg': 'mp3',
  'audio/wav': 'wav',
  'audio/x-wav': 'wav',
  'audio/ogg': 'ogg',
  'audio/webm': 'weba',
  'audio/aac': 'aac',
  'audio/flac': 'flac',
  'video/mp4': 'mp4',
  'video/webm': 'webm',
  'video/ogg': 'ogv',
  'video/quicktime': 'mov',
  'font/woff2': 'woff2',
  'font/woff': 'woff',
}

/** A file extension for a content type (`bin` for an unknown binary, `txt` for unknown text). */
export function extensionOf(contentType: string | undefined, binary = false): string {
  const ct = mime(contentType)
  const known = EXTENSIONS[ct]
  if (known) return known
  if (ct.includes('json')) return 'json'
  if (/[+/]xml$/.test(ct)) return 'xml'
  if (ct.startsWith('text/')) return 'txt'
  return binary ? 'bin' : 'txt'
}

/** The name of a downloaded response: the server's `fileName`, else `response.<ext>`. */
export function downloadName(r: Pick<SendResult, 'fileName' | 'contentType' | 'bodyBase64' | 'binary'>): string {
  const name = r.fileName?.replace(/[\\/:*?"<>|]+/g, '_').trim()
  if (name) return name
  return `response.${extensionOf(r.contentType, r.bodyBase64 !== undefined || !!r.binary)}`
}

export function base64ToBytes(b64: string): Uint8Array<ArrayBuffer> {
  const bin = atob(b64)
  const bytes = new Uint8Array(bin.length)
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i)
  return bytes
}

/** The first bytes of the base64 body only (a whole decode is not needed for a dump). */
export function headBytes(b64: string, count: number): Uint8Array {
  const chars = Math.ceil(count / 3) * 4
  return base64ToBytes(b64.slice(0, chars)).slice(0, count)
}

/** A classic hex dump: offset, 16 bytes in hex, then their printable ASCII. */
export function hexDump(bytes: Uint8Array): string {
  const lines: string[] = []
  for (let off = 0; off < bytes.length; off += 16) {
    const row = bytes.subarray(off, off + 16)
    const hex = Array.from(row, (b) => b.toString(16).padStart(2, '0'))
    const left = hex.slice(0, 8).join(' ')
    const right = hex.slice(8).join(' ')
    const ascii = Array.from(row, (b) => (b >= 0x20 && b < 0x7f ? String.fromCharCode(b) : '.')).join('')
    lines.push(`${off.toString(16).padStart(8, '0')}  ${left.padEnd(23)}  ${right.padEnd(23)}  |${ascii}|`)
  }
  return lines.join('\n')
}

/** The decoded size of a base64 string. */
export function base64Size(b64: string): number {
  const s = b64.replace(/\s+/g, '')
  if (!s) return 0
  const pad = s.endsWith('==') ? 2 : s.endsWith('=') ? 1 : 0
  return Math.floor((s.length * 3) / 4) - pad
}
