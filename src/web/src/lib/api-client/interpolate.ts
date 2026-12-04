// `{{name}}` interpolation, the same rules as the server: one pass, unknown names left as-is.

const VAR_RE = /\{\{\s*([^{}\s]+)\s*\}\}/g

export const DYNAMIC_VARIABLES = ['$guid', '$timestamp', '$isoTimestamp', '$randomInt'] as const

export function isDynamicVariable(name: string): boolean {
  return (DYNAMIC_VARIABLES as readonly string[]).includes(name)
}

function guid(): string {
  const c = globalThis.crypto
  if (c && typeof c.randomUUID === 'function') return c.randomUUID()
  return 'xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx'.replace(/[xy]/g, (ch) => {
    const r = Math.floor(Math.random() * 16)
    return (ch === 'x' ? r : (r & 0x3) | 0x8).toString(16)
  })
}

function dynamicValue(name: string): string | undefined {
  switch (name) {
    case '$guid': return guid()
    case '$timestamp': return String(Math.floor(Date.now() / 1000))
    case '$isoTimestamp': return new Date().toISOString()
    case '$randomInt': return String(Math.floor(Math.random() * 1001))
    default: return undefined
  }
}

export function interpolate(text: string, vars: Record<string, string>): string {
  if (!text || !text.includes('{{')) return text
  return text.replace(VAR_RE, (match, name: string) => {
    if (Object.prototype.hasOwnProperty.call(vars, name)) return vars[name] ?? ''
    return dynamicValue(name) ?? match
  })
}

/** The distinct variable names used in a text, in order of appearance (dynamic ones included). */
export function findVariables(text: string): string[] {
  const out: string[] = []
  if (!text) return out
  for (const m of text.matchAll(VAR_RE)) {
    const name = m[1]
    if (name && !out.includes(name)) out.push(name)
  }
  return out
}
