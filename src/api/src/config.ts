import { z } from 'zod'

/** docker-compose passes `${VAR:-}` as an empty string: read it as unset. */
function unsetIfEmpty<T extends z.ZodTypeAny>(schema: T) {
  return z.preprocess(
    (v) => (typeof v === 'string' && v.trim() === '' ? undefined : v),
    schema.optional(),
  )
}

const ConfigSchema = z.object({
  DBLUMI_ENCRYPTION_KEY: z
    .string()
    .regex(/^[0-9a-fA-F]{64}$/, 'DBLUMI_ENCRYPTION_KEY must be 32 bytes (64 hex chars)'),
  DATABASE_PATH: z.string().default('./data/dblumi.db'),
  // When set, SQLite connections may only open files inside this directory.
  SQLITE_ALLOWED_DIR: z.string().optional(),
  JWT_SECRET: z
    .string()
    .min(32, 'JWT_SECRET must be at least 32 characters'),
  BASE_URL: z.string().url().default('http://localhost:3000'),
  PORT: z.coerce.number().int().default(3000),
  LOG_LEVEL: z
    .enum(['fatal', 'error', 'warn', 'info', 'debug', 'trace'])
    .default('info'),
  DBLUMI_TELEMETRY: z
    .string()
    .transform((v) => v === 'true')
    .default('false'),
  // ── AI copilot — see lib/ai-provider.ts for how these resolve ──
  AI_PROVIDER: unsetIfEmpty(
    z.preprocess(
      (v) => (typeof v === 'string' ? v.trim().toLowerCase() : v),
      z.enum(['anthropic', 'openai', 'mistral', 'openai-compatible', 'none']),
    ),
  ),
  AI_API_KEY: unsetIfEmpty(z.string()),
  AI_MODEL: unsetIfEmpty(z.string()),
  AI_BASE_URL: unsetIfEmpty(z.string().trim().url()),
  AI_HOURLY_QUOTA: z.preprocess(
    (v) => (typeof v === 'string' && v.trim() === '' ? undefined : v),
    z.coerce.number().int().positive().optional(),
  ),
  ANTHROPIC_API_KEY: unsetIfEmpty(z.string()),
  OPENAI_API_KEY: unsetIfEmpty(z.string()),
  // Set to false to accept self-signed / untrusted TLS certificates from the AI provider
  // (corporate proxies, internal gateways). Only affects AI provider calls.
  AI_PROVIDER_SSL_VERIFY: z
    .string()
    .transform((v) => !['false', '0', 'no', 'off'].includes(v.trim().toLowerCase()))
    .default('true'),
  GITHUB_CLIENT_ID: z.string().optional(),
  GITHUB_CLIENT_SECRET: z.string().optional(),
  GOOGLE_CLIENT_ID: z.string().optional(),
  GOOGLE_CLIENT_SECRET: z.string().optional(),
  KEYCLOAK_ISSUER: z.string().url().optional(),
  KEYCLOAK_CLIENT_ID: z.string().optional(),
  KEYCLOAK_CLIENT_SECRET: z.string().optional(),
  // ── SMTP (optional — required for password reset emails) ──
  SMTP_HOST: z.string().optional(),
  SMTP_PORT: z.coerce.number().int().default(587),
  SMTP_USER: z.string().optional(),
  SMTP_PASS: z.string().optional(),
  SMTP_FROM: z.string().optional(),
})

const result = ConfigSchema.safeParse(process.env)

if (!result.success) {
  console.error('❌ Invalid environment configuration:')
  for (const issue of result.error.issues) {
    console.error(`  ${issue.path.join('.')}: ${issue.message}`)
  }
  process.exit(1)
}

export const config = result.data
