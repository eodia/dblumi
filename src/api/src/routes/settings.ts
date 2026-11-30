import { Hono } from 'hono'
import { authMiddleware } from '../middleware/auth.js'
import { aiSettings } from '../lib/ai-provider.js'
import { config } from '../config.js'
import { isSmtpConfigured } from '../lib/mailer.js'
import type { AuthVariables } from '../middleware/auth.js'

const settingsRouter = new Hono<AuthVariables>()

// Public — needed on login page to show OAuth buttons and forgot-password link
settingsRouter.get('/auth-providers', (c) => {
  return c.json({
    keycloak: !!(config.KEYCLOAK_ISSUER && config.KEYCLOAK_CLIENT_ID && config.KEYCLOAK_CLIENT_SECRET),
    github: !!(config.GITHUB_CLIENT_ID && config.GITHUB_CLIENT_SECRET),
    google: !!(config.GOOGLE_CLIENT_ID && config.GOOGLE_CLIENT_SECRET),
    smtpConfigured: isSmtpConfigured(),
  })
})

// Protected routes
settingsRouter.get('/copilot-info', authMiddleware, (c) => {
  const { provider, model, enabled, hourlyQuota } = aiSettings()
  return c.json({ provider, model, enabled, hourlyQuota })
})

export { settingsRouter }
