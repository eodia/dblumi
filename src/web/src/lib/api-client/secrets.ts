// Personal values of variables and secret helpers: which secrets still need a value, and
// the "convert to secret" quick action that moves a literal credential into a variable.

import type { ApiAuth, ApiRequestSpec, ApiVar, KV } from './types'
import { findVariables, isDynamicVariable } from './interpolate'

/** A user's personal value of a variable, as returned by the server: never the value itself. */
export type PersonalVar = { environmentId: string | null; name: string; hasValue: boolean; updatedAt: string }

export function hasPersonalValue(personal: PersonalVar[] | undefined, environmentId: string | null, name: string): boolean {
  const n = name.trim()
  return !!n && (personal ?? []).some((p) => p.hasValue && p.name === n && p.environmentId === environmentId)
}

/** A secret with no shared value, which the user has not set for themselves either. */
export function needsPersonalValue(v: ApiVar, personal: boolean): boolean {
  return v.enabled && v.secret && !!v.name.trim() && !v.hasValue && !v.value && !personal
}

/** The `{{variables}}` a request uses (dynamic ones left out), in its URL, params, headers, auth and body. */
export function usedVariables(spec: Pick<ApiRequestSpec, 'url' | 'params' | 'headers' | 'auth' | 'body'>): string[] {
  const texts: string[] = [spec.url]
  const kvs = (rows: KV[]) => { for (const r of rows) if (r.enabled) texts.push(r.name, r.value) }
  kvs(spec.params)
  kvs(spec.headers)
  const a = spec.auth
  if (a.type === 'bearer') texts.push(a.token)
  else if (a.type === 'basic') texts.push(a.username, a.password)
  else if (a.type === 'apikey') texts.push(a.key, a.value)
  const b = spec.body
  if (b.mode === 'json' || b.mode === 'text' || b.mode === 'xml') texts.push(b.content)
  else if (b.mode === 'form' || b.mode === 'multipart') kvs(b.fields)
  else if (b.mode === 'graphql') texts.push(b.query, b.variables)
  const out: string[] = []
  for (const t of texts) for (const n of findVariables(t)) if (!isDynamicVariable(n) && !out.includes(n)) out.push(n)
  return out
}

/**
 * The used variables whose value would be empty because they are secrets nobody gave a value: neither
 * shared nor personal. `layers`: the collection and the selected environment, highest precedence first;
 * `overridden`: the names defined above them (folders, request, runtime), which win anyway.
 */
export function missingSecretValues(
  used: string[],
  layers: { vars: ApiVar[]; environmentId: string | null }[],
  personal: PersonalVar[] | undefined,
  overridden: Iterable<string> = [],
): string[] {
  const skip = new Set(overridden)
  const out: string[] = []
  for (const name of used) {
    if (skip.has(name)) continue
    for (const layer of layers) {
      const v = layer.vars.find((x) => x.enabled && x.name.trim() === name)
      if (!v) continue
      if (needsPersonalValue(v, hasPersonalValue(personal, layer.environmentId, name))) out.push(name)
      break
    }
  }
  return out
}

// ── "Convertir en secret" ──

export type CredentialTarget =
  | { kind: 'auth'; field: 'token' | 'password' | 'value' }
  | { kind: 'header'; index: number }

export type CredentialCandidate = { target: CredentialTarget; label: string; value: string; suggested: string }

const SENSITIVE_HEADER = /^(authorization|proxy-authorization|cookie|x-api-key|api-key|apikey|x-auth-token|x-access-token)$|token|secret|api[-_]?key|password|passwd/i
const SCHEME = /^(Bearer|Basic|Token|Digest|ApiKey)\s+(\S.*)$/i

/** A literal: non-empty, without any `{{variable}}`. */
function literal(v: string): boolean {
  return !!v.trim() && !v.includes('{{')
}

/** A camelCase variable name from a header or key name (`X-Api-Key` → `xApiKey`). */
export function varNameFrom(text: string, fallback = 'secret'): string {
  const words = text.split(/[^A-Za-z0-9]+/).filter(Boolean)
  if (!words.length) return fallback
  const name = words.map((w, i) => (i === 0 ? w.toLowerCase() : w[0]!.toUpperCase() + w.slice(1).toLowerCase())).join('')
  return /^[0-9]/.test(name) ? `${fallback}${name}` : name
}

/** `base`, else `base2`, `base3`… not in `taken`. */
export function uniqueVarName(base: string, taken: Iterable<string>): string {
  const used = new Set(taken)
  if (!used.has(base)) return base
  let n = 2
  while (used.has(`${base}${n}`)) n++
  return `${base}${n}`
}

/** The literal credentials of a request or scope: its auth secret and its sensitive headers. */
export function credentialCandidates(spec: { auth: ApiAuth; headers: KV[] }): CredentialCandidate[] {
  const out: CredentialCandidate[] = []
  const a = spec.auth
  if (a.type === 'bearer' && literal(a.token)) out.push({ target: { kind: 'auth', field: 'token' }, label: 'Bearer', value: a.token.trim(), suggested: 'token' })
  if (a.type === 'basic' && literal(a.password)) out.push({ target: { kind: 'auth', field: 'password' }, label: 'Basic', value: a.password, suggested: 'password' })
  if (a.type === 'apikey' && literal(a.value)) out.push({ target: { kind: 'auth', field: 'value' }, label: a.key || 'API key', value: a.value, suggested: varNameFrom(a.key, 'apiKey') })
  spec.headers.forEach((h, index) => {
    if (!h.enabled || !SENSITIVE_HEADER.test(h.name.trim()) || !literal(h.value)) return
    const scheme = SCHEME.exec(h.value.trim())
    const value = scheme ? scheme[2]!.trim() : h.value.trim()
    if (value.includes('{{')) return
    const suggested = /^(proxy-)?authorization$/i.test(h.name.trim()) ? (scheme && /^basic$/i.test(scheme[1]!) ? 'basicAuth' : 'token') : varNameFrom(h.name)
    out.push({ target: { kind: 'header', index }, label: h.name.trim(), value, suggested })
  })
  return out
}

/** Replaces the credential at `target` by `{{name}}` (an `Authorization` scheme is kept: `Bearer {{name}}`). */
export function replaceWithVariable<T extends { auth: ApiAuth; headers: KV[] }>(spec: T, target: CredentialTarget, name: string): T {
  const ref = `{{${name}}}`
  if (target.kind === 'auth') {
    const a = spec.auth
    if (target.field === 'token' && a.type === 'bearer') return { ...spec, auth: { ...a, token: ref } }
    if (target.field === 'password' && a.type === 'basic') return { ...spec, auth: { ...a, password: ref } }
    if (target.field === 'value' && a.type === 'apikey') return { ...spec, auth: { ...a, value: ref } }
    return spec
  }
  const headers = spec.headers.map((h, i) => {
    if (i !== target.index) return h
    const scheme = SCHEME.exec(h.value.trim())
    return { ...h, value: scheme ? `${scheme[1]} ${ref}` : ref }
  })
  return { ...spec, headers }
}
