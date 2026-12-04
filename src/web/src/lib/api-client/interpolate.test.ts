import { describe, it, expect } from 'vitest'
import { findVariables, interpolate } from './interpolate'
import { defaultRequestSpec, normalizeRequestSpec, normalizeScopeSpec } from './types'

describe('interpolate', () => {
  it('replaces known variables in one pass and keeps unknown ones', () => {
    expect(interpolate('{{ baseUrl }}/users/{{id}}?q={{missing}}', { baseUrl: 'https://x.dev', id: '{{baseUrl}}' }))
      .toBe('https://x.dev/users/{{baseUrl}}?q={{missing}}')
  })

  it('resolves the dynamic variables unless a variable overrides them', () => {
    expect(interpolate('{{$guid}}', {})).toMatch(/^[0-9a-f-]{36}$/)
    expect(Number(interpolate('{{$timestamp}}', {}))).toBeGreaterThan(1_600_000_000)
    expect(interpolate('{{$isoTimestamp}}', {})).toMatch(/^\d{4}-\d\d-\d\dT/)
    const n = Number(interpolate('{{$randomInt}}', {}))
    expect(n).toBeGreaterThanOrEqual(0)
    expect(n).toBeLessThanOrEqual(1000)
    expect(interpolate('{{$guid}}', { $guid: 'fixed' })).toBe('fixed')
  })

  it('finds the distinct variable names', () => {
    expect(findVariables('{{a}} {{ b }} {{a}} {{$guid}} {not} {{}}')).toEqual(['a', 'b', '$guid'])
  })
})

describe('normalizeRequestSpec', () => {
  it('fills the defaults of a partial or invalid spec', () => {
    expect(normalizeRequestSpec(null)).toEqual(defaultRequestSpec())
    const spec = normalizeRequestSpec({
      method: 'post',
      url: 'http://x',
      headers: [{ name: 'A', value: 1 }, 'junk'],
      body: { mode: 'json' },
      auth: { type: 'apikey', key: 'k' },
      asserts: [{ expr: 'res.status', op: 'eq', value: '200' }, { expr: 'x', op: 'between' }],
      settings: { timeoutMs: -1, followRedirects: false },
    })
    expect(spec.method).toBe('POST')
    expect(spec.headers).toEqual([{ name: 'A', value: '1', enabled: true }])
    expect(spec.body).toEqual({ mode: 'json', content: '' })
    expect(spec.auth).toEqual({ type: 'apikey', key: 'k', value: '', in: 'header' })
    expect(spec.asserts).toHaveLength(1)
    expect(spec.settings).toEqual({ followRedirects: false })
  })

  it('never keeps a folder variable secret', () => {
    const spec = normalizeScopeSpec({ vars: [{ name: 'a', value: 'b', secret: true }] }, 'folder')
    expect(spec.vars[0]).toEqual({ name: 'a', value: 'b', secret: false, enabled: true })
    expect(spec.auth).toEqual({ type: 'inherit' })
    expect(normalizeScopeSpec({}, 'collection').auth).toEqual({ type: 'none' })
  })
})
