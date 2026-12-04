import { describe, expect, it } from 'vitest'
import { normalizeRequestSpec } from './types'
import {
  credentialCandidates, hasPersonalValue, missingSecretValues, needsPersonalValue, replaceWithVariable, uniqueVarName, usedVariables, varNameFrom,
  type PersonalVar,
} from './secrets'

const personal: PersonalVar[] = [
  { environmentId: null, name: 'token', hasValue: true, updatedAt: '' },
  { environmentId: 'e1', name: 'key', hasValue: true, updatedAt: '' },
]

describe('personal values', () => {
  it('are matched per scope', () => {
    expect(hasPersonalValue(personal, null, 'token')).toBe(true)
    expect(hasPersonalValue(personal, 'e1', 'token')).toBe(false)
    expect(hasPersonalValue(personal, 'e1', 'key')).toBe(true)
    expect(hasPersonalValue(undefined, null, 'token')).toBe(false)
  })

  it('are required by the secrets without a shared value', () => {
    const v = { name: 'token', value: '', secret: true, enabled: true }
    expect(needsPersonalValue(v, false)).toBe(true)
    expect(needsPersonalValue(v, true)).toBe(false)
    expect(needsPersonalValue({ ...v, hasValue: true }, false)).toBe(false)
    expect(needsPersonalValue({ ...v, secret: false }, false)).toBe(false)
    expect(needsPersonalValue({ ...v, enabled: false }, false)).toBe(false)
  })

  it('finds the used secrets nobody gave a value', () => {
    const spec = normalizeRequestSpec({
      url: '{{baseUrl}}/x?k={{key}}&{{$guid}}',
      headers: [{ name: 'X-A', value: '{{apiKey}}', enabled: true }, { name: 'X-Off', value: '{{off}}', enabled: false }],
      auth: { type: 'bearer', token: '{{token}}' },
    })
    expect(usedVariables(spec)).toEqual(['baseUrl', 'key', 'apiKey', 'token'])
    const secret = (name: string) => ({ name, value: '', secret: true, enabled: true })
    const collection = { environmentId: null, vars: [secret('token'), secret('apiKey'), secret('key')] }
    const env = { environmentId: 'e1', vars: [secret('key')] }
    expect(missingSecretValues(usedVariables(spec), [env, collection], personal)).toEqual(['apiKey'])
    expect(missingSecretValues(usedVariables(spec), [env, collection], personal, ['apiKey'])).toEqual([])
    expect(missingSecretValues(usedVariables(spec), [collection], [])).toEqual(['key', 'apiKey', 'token'])
  })
})

describe('convert to secret', () => {
  it('finds the literal credentials', () => {
    const c = credentialCandidates({
      auth: { type: 'apikey', key: 'X-Api-Key', value: 'k-123', in: 'header' },
      headers: [
        { name: 'Authorization', value: 'Bearer abc.def', enabled: true },
        { name: 'X-Auth-Token', value: '{{t}}', enabled: true },
        { name: 'Accept', value: 'application/json', enabled: true },
        { name: 'Cookie', value: 'sid=1', enabled: false },
      ],
    })
    expect(c.map((x) => [x.label, x.value, x.suggested])).toEqual([['X-Api-Key', 'k-123', 'xApiKey'], ['Authorization', 'abc.def', 'token']])
    expect(credentialCandidates({ auth: { type: 'bearer', token: '{{token}}' }, headers: [] })).toEqual([])
    expect(credentialCandidates({ auth: { type: 'basic', username: 'u', password: 'p' }, headers: [] })[0]?.suggested).toBe('password')
  })

  it('replaces them by a variable, keeping the scheme', () => {
    const spec = { auth: { type: 'bearer' as const, token: 'abc' }, headers: [{ name: 'Authorization', value: 'Basic dXM6cA==', enabled: true }] }
    expect(replaceWithVariable(spec, { kind: 'auth', field: 'token' }, 'token').auth).toEqual({ type: 'bearer', token: '{{token}}' })
    expect(replaceWithVariable(spec, { kind: 'header', index: 0 }, 'basicAuth').headers[0]!.value).toBe('Basic {{basicAuth}}')
    expect(replaceWithVariable(spec, { kind: 'auth', field: 'password' }, 'x')).toBe(spec)
  })

  it('names the variable', () => {
    expect(varNameFrom('X-Api-Key')).toBe('xApiKey')
    expect(varNameFrom('--')).toBe('secret')
    expect(varNameFrom('2fa')).toBe('secret2fa')
    expect(uniqueVarName('token', ['token', 'token2'])).toBe('token3')
    expect(uniqueVarName('token', [])).toBe('token')
  })
})
