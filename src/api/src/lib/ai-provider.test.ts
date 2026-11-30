import { beforeEach, describe, expect, it, vi } from 'vitest'

type AiConfig = {
  AI_PROVIDER?: string | undefined
  AI_API_KEY?: string | undefined
  AI_MODEL?: string | undefined
  AI_BASE_URL?: string | undefined
  AI_HOURLY_QUOTA: number | undefined
  ANTHROPIC_API_KEY?: string | undefined
  OPENAI_API_KEY?: string | undefined
  AI_PROVIDER_SSL_VERIFY: boolean
}

const mocks = vi.hoisted(() => ({ config: {} as AiConfig }))
vi.mock('../config.js', () => ({ config: mocks.config }))

const { aiSettings, aiDisabledReason, legacyAiVariables, takeAiQuota, resetAiQuota } =
  await import('./ai-provider.js')

function setEnv(vars: Partial<AiConfig>): void {
  for (const key of Object.keys(mocks.config)) delete (mocks.config as Record<string, unknown>)[key]
  Object.assign(mocks.config, { AI_HOURLY_QUOTA: undefined, AI_PROVIDER_SSL_VERIFY: true }, vars)
}

describe('aiSettings', () => {
  beforeEach(() => setEnv({}))

  it('is off when nothing is configured', () => {
    const s = aiSettings()
    expect(s.provider).toBe('none')
    expect(s.enabled).toBe(false)
  })

  it('infers anthropic from ANTHROPIC_API_KEY, before openai', () => {
    setEnv({ ANTHROPIC_API_KEY: 'sk-ant', OPENAI_API_KEY: 'sk-oai' })
    expect(aiSettings()).toMatchObject({
      provider: 'anthropic', apiKey: 'sk-ant', model: 'claude-sonnet-5-5', baseURL: undefined, enabled: true,
    })
  })

  it('infers openai from OPENAI_API_KEY', () => {
    setEnv({ OPENAI_API_KEY: 'sk-oai' })
    expect(aiSettings()).toMatchObject({ provider: 'openai', apiKey: 'sk-oai', model: 'gpt-4.1', enabled: true })
  })

  it('prefers AI_API_KEY and AI_MODEL', () => {
    setEnv({ AI_PROVIDER: 'openai', AI_API_KEY: 'k', AI_MODEL: 'gpt-x', ANTHROPIC_API_KEY: 'sk-ant' })
    expect(aiSettings()).toMatchObject({ provider: 'openai', apiKey: 'k', model: 'gpt-x' })
  })

  it("defaults mistral's address and model", () => {
    setEnv({ AI_PROVIDER: 'mistral', AI_API_KEY: 'k' })
    expect(aiSettings()).toMatchObject({
      baseURL: 'https://api.mistral.ai/v1', model: 'mistral-large-latest', enabled: true,
    })
  })

  it('requires AI_BASE_URL for openai-compatible', () => {
    setEnv({ AI_PROVIDER: 'openai-compatible', AI_API_KEY: 'k' })
    expect(aiSettings().enabled).toBe(false)
    expect(aiDisabledReason()).toMatch(/AI_BASE_URL/)
    setEnv({ AI_PROVIDER: 'openai-compatible', AI_API_KEY: 'k', AI_BASE_URL: 'http://llm:8000/v1' })
    expect(aiSettings()).toMatchObject({ baseURL: 'http://llm:8000/v1', model: 'gpt-4.1', enabled: true })
  })

  it('stays off without a key, even for openai-compatible', () => {
    setEnv({ AI_PROVIDER: 'openai-compatible', AI_BASE_URL: 'http://llm:8000/v1' })
    expect(aiDisabledReason()).toMatch(/AI_API_KEY/)
  })

  it('AI_PROVIDER=none wins over a key', () => {
    setEnv({ AI_PROVIDER: 'none', ANTHROPIC_API_KEY: 'sk-ant' })
    expect(aiSettings().enabled).toBe(false)
  })
})

describe('legacyAiVariables', () => {
  it('lists the obsolete variables still set', () => {
    expect(legacyAiVariables({ OLLAMA_BASE_URL: 'http://x', MISTRAL_API_KEY: ' ', OPENAI_API_KEY: 'k' }))
      .toEqual(['OLLAMA_BASE_URL'])
  })
})

describe('takeAiQuota', () => {
  beforeEach(() => {
    setEnv({ AI_HOURLY_QUOTA: 2 })
    resetAiQuota()
  })

  it('counts messages per person over a sliding hour', () => {
    const t0 = 1_000_000
    expect(takeAiQuota('u1', t0).allowed).toBe(true)
    expect(takeAiQuota('u1', t0 + 1000).allowed).toBe(true)
    const refused = takeAiQuota('u1', t0 + 2000)
    expect(refused).toMatchObject({ allowed: false, limit: 2, retryAfterSec: 3598 })
    expect(takeAiQuota('u2', t0 + 2000).allowed).toBe(true)
    expect(takeAiQuota('u1', t0 + 3_600_000).allowed).toBe(true)
  })

  it('never refuses when no quota is set', () => {
    setEnv({ AI_HOURLY_QUOTA: undefined })
    for (let i = 0; i < 1000; i++) expect(takeAiQuota('u1', i).allowed).toBe(true)
  })
})
