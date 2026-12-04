// Suggestions for the header editors: common request header names and their usual values.

const MEDIA_TYPES = [
  'application/json',
  'application/xml',
  'application/x-www-form-urlencoded',
  'multipart/form-data',
  'text/plain',
  'text/html',
  'text/csv',
  'application/octet-stream',
  'application/graphql',
  'application/ld+json',
  'application/merge-patch+json',
  'application/json-patch+json',
  'application/problem+json',
  'application/pdf',
]

const ENCODINGS = ['gzip', 'deflate', 'br', 'zstd', 'identity', 'gzip, deflate, br']

const HEADER_VALUES: Record<string, string[]> = {
  'accept': ['*/*', ...MEDIA_TYPES, 'application/json, text/plain, */*', 'text/event-stream'],
  'accept-charset': ['utf-8', 'iso-8859-1'],
  'accept-encoding': ENCODINGS,
  'accept-language': ['fr-FR', 'en-US', 'fr-FR,fr;q=0.9,en;q=0.8', 'en-US,en;q=0.9'],
  'authorization': ['Bearer {{token}}', 'Basic ', 'Bearer ', 'Digest ', 'ApiKey '],
  'cache-control': ['no-cache', 'no-store', 'max-age=0', 'no-cache, no-store, must-revalidate', 'only-if-cached'],
  'connection': ['keep-alive', 'close'],
  'content-disposition': ['attachment', 'inline', 'attachment; filename="file.txt"', 'form-data; name="file"'],
  'content-encoding': ENCODINGS,
  'content-language': ['fr-FR', 'en-US'],
  'content-type': [...MEDIA_TYPES, 'application/json; charset=utf-8', 'text/plain; charset=utf-8'],
  'dnt': ['1', '0'],
  'expect': ['100-continue'],
  'pragma': ['no-cache'],
  'prefer': ['return=representation', 'return=minimal', 'respond-async', 'wait=10'],
  'te': ['trailers', 'gzip', 'deflate'],
  'upgrade-insecure-requests': ['1'],
  'user-agent': ['dblumi', 'Mozilla/5.0', 'curl/8.0'],
  'x-requested-with': ['XMLHttpRequest'],
  'x-forwarded-proto': ['https', 'http'],
  'x-request-id': ['{{$guid}}'],
  'x-correlation-id': ['{{$guid}}'],
  'idempotency-key': ['{{$guid}}'],
}

export const HEADER_NAMES = [
  'Accept',
  'Accept-Charset',
  'Accept-Encoding',
  'Accept-Language',
  'Authorization',
  'Cache-Control',
  'Connection',
  'Content-Disposition',
  'Content-Encoding',
  'Content-Language',
  'Content-Length',
  'Content-Type',
  'Cookie',
  'DNT',
  'Expect',
  'Forwarded',
  'From',
  'Host',
  'Idempotency-Key',
  'If-Match',
  'If-Modified-Since',
  'If-None-Match',
  'If-Range',
  'If-Unmodified-Since',
  'Ocp-Apim-Subscription-Key',
  'Origin',
  'Pragma',
  'Prefer',
  'Range',
  'Referer',
  'TE',
  'Upgrade-Insecure-Requests',
  'User-Agent',
  'Via',
  'X-API-Key',
  'X-Correlation-ID',
  'X-Forwarded-For',
  'X-Forwarded-Host',
  'X-Forwarded-Proto',
  'X-Request-ID',
  'X-Requested-With',
  'api-key',
]

/** The usual values of a header (case-insensitive name), none when it has no typical value. */
export function headerValues(name: string): string[] {
  return HEADER_VALUES[name.trim().toLowerCase()] ?? []
}

/**
 * The options matching a typed text: those starting with it first, then those containing it,
 * at most `limit`. An exact match alone gives nothing to suggest.
 */
export function matchSuggestions(options: string[], text: string, limit = 12): string[] {
  const q = text.trim().toLowerCase()
  if (!q) return options.slice(0, limit)
  const starts: string[] = []
  const contains: string[] = []
  for (const o of options) {
    const l = o.toLowerCase()
    if (l === q) continue
    if (l.startsWith(q)) starts.push(o)
    else if (l.includes(q)) contains.push(o)
  }
  return [...starts, ...contains].slice(0, limit)
}
