import { config } from '../config.js'

export type AiProvider = 'anthropic' | 'openai' | 'mistral' | 'openai-compatible' | 'none'

export type AiSettings = {
  provider: AiProvider
  apiKey: string | undefined
  model: string
  /** undefined: the SDK's own address (Anthropic, OpenAI). */
  baseURL: string | undefined
  /** Copilot messages per person per hour; null = unlimited. */
  hourlyQuota: number | null
  sslVerify: boolean
  /** A provider, a key, and — for openai-compatible — an address. */
  enabled: boolean
}

/** Variables of the former configuration, read no more since the AI_* rework. */
export const LEGACY_AI_VARIABLES = [
  'ANTHROPIC_MODEL',
  'OPENAI_MODEL',
  'MISTRAL_API_KEY',
  'MISTRAL_MODEL',
  'AZURE_OPENAI_API_KEY',
  'AZURE_OPENAI_ENDPOINT',
  'AZURE_OPENAI_DEPLOYMENT',
  'OLLAMA_BASE_URL',
  'OLLAMA_MODEL',
] as const

function defaultModel(provider: AiProvider): string {
  if (provider === 'anthropic') return 'claude-sonnet-5-5'
  if (provider === 'mistral') return 'mistral-large-latest'
  return 'gpt-4.1'
}

/** The AI configuration, resolved from the environment at call time. */
export function aiSettings(): AiSettings {
  const provider: AiProvider =
    config.AI_PROVIDER ??
    (config.ANTHROPIC_API_KEY ? 'anthropic' : config.OPENAI_API_KEY ? 'openai' : 'none')
  const apiKey = config.AI_API_KEY ?? config.ANTHROPIC_API_KEY ?? config.OPENAI_API_KEY
  const baseURL =
    config.AI_BASE_URL ?? (provider === 'mistral' ? 'https://api.mistral.ai/v1' : undefined)
  const enabled =
    provider !== 'none' && !!apiKey && (provider !== 'openai-compatible' || !!baseURL)
  return {
    provider,
    apiKey,
    model: config.AI_MODEL ?? defaultModel(provider),
    baseURL,
    hourlyQuota: config.AI_HOURLY_QUOTA ?? null,
    sslVerify: config.AI_PROVIDER_SSL_VERIFY,
    enabled,
  }
}

/** Why the copilot is off, for the startup log and the error shown to users. */
export function aiDisabledReason(s: AiSettings = aiSettings()): string | null {
  if (s.provider === 'none') return 'AI_PROVIDER is none (or no ANTHROPIC_API_KEY / OPENAI_API_KEY is set)'
  if (!s.apiKey) return 'AI_API_KEY is missing'
  if (s.provider === 'openai-compatible' && !s.baseURL) return 'AI_BASE_URL is required for openai-compatible'
  return null
}

/** Old variables still set in the environment — the migration hint of the startup log. */
export function legacyAiVariables(env: NodeJS.ProcessEnv = process.env): string[] {
  return LEGACY_AI_VARIABLES.filter((name) => !!env[name]?.trim())
}

// ── Hourly quota: copilot messages per person ──────────────────────────────

const HOUR_MS = 60 * 60 * 1000
const calls = new Map<string, number[]>()

/**
 * Counts one copilot message for `userId` and says whether it fits in the
 * hourly quota (always allowed when no quota is set). In memory: the window
 * restarts with the process.
 */
export function takeAiQuota(userId: string, now = Date.now()): { allowed: boolean; limit: number | null; retryAfterSec: number } {
  const limit = aiSettings().hourlyQuota
  if (limit === null) return { allowed: true, limit, retryAfterSec: 0 }
  const recent = (calls.get(userId) ?? []).filter((t) => now - t < HOUR_MS)
  if (recent.length >= limit) {
    calls.set(userId, recent)
    const retryAfterSec = Math.max(1, Math.ceil((recent[0]! + HOUR_MS - now) / 1000))
    return { allowed: false, limit, retryAfterSec }
  }
  recent.push(now)
  calls.set(userId, recent)
  return { allowed: true, limit, retryAfterSec: 0 }
}

/** Test hook. */
export function resetAiQuota(): void {
  calls.clear()
}
