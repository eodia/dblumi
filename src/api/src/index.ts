import { serve } from '@hono/node-server'
import { WebSocketServer } from 'ws'
import { config } from './config.js'
import { logger } from './logger.js'
import { app } from './app.js'
import { runMigrations } from './db/migrate.js'
import { authenticateCollabUser } from './collab/collab-auth.js'
import { handleCollabConnection } from './collab/collab-server.js'
import { db } from './db/index.js'
import { users } from './db/schema.js'
import { eq } from 'drizzle-orm'
import { aiSettings, aiDisabledReason, legacyAiVariables } from './lib/ai-provider.js'

function logAiConfiguration(): void {
  const ai = aiSettings()
  const legacy = legacyAiVariables()
  if (legacy.length > 0) {
    logger.warn(
      { variables: legacy },
      'Obsolete AI variables are ignored — configure the copilot with AI_PROVIDER, AI_API_KEY, AI_MODEL and AI_BASE_URL',
    )
  }
  const reason = aiDisabledReason(ai)
  if (reason) {
    logger.info(`AI copilot disabled: ${reason}`)
    return
  }
  logger.info(
    { provider: ai.provider, model: ai.model, baseURL: ai.baseURL, hourlyQuota: ai.hourlyQuota ?? 'unlimited' },
    'AI copilot enabled',
  )
  if (!ai.sslVerify) {
    logger.warn('AI_PROVIDER_SSL_VERIFY=false: the AI provider TLS certificate is not verified (AI calls only)')
  }
}

async function main() {
  await runMigrations()
  logAiConfiguration()

  const server = serve(
    {
      fetch: app.fetch,
      port: config.PORT,
    },
    (info) => {
      logger.info(
        { port: info.port, url: config.BASE_URL },
        `🚀 dblumi API listening on port ${info.port}`
      )
    }
  )

  // WebSocket server for collaborative editing
  const wss = new WebSocketServer({ noServer: true })

  server.on('upgrade', async (request, socket, head) => {
    const url = new URL(request.url ?? '', `http://${request.headers.host}`)
    const match = url.pathname.match(/^\/ws\/collab\/([a-f0-9-]+)$/)

    if (!match) {
      socket.destroy()
      return
    }

    const queryId = match[1]!
    const token = url.searchParams.get('token')

    if (!token) {
      socket.write('HTTP/1.1 401 Unauthorized\r\n\r\n')
      socket.destroy()
      return
    }

    const user = await authenticateCollabUser(token, queryId)
    if (!user) {
      socket.write('HTTP/1.1 403 Forbidden\r\n\r\n')
      socket.destroy()
      return
    }

    wss.handleUpgrade(request, socket, head, async (ws) => {
      const clientId = Math.floor(Math.random() * 2147483647)
      const userRows = await db
        .select({ name: users.name, avatarUrl: users.avatarUrl })
        .from(users)
        .where(eq(users.id, user.userId))
        .limit(1)
      const userRow = userRows[0]
      logger.info({ queryId, userId: user.userId }, 'Collab WebSocket connected')
      handleCollabConnection(ws, queryId, clientId, {
        userId: user.userId,
        userName: userRow?.name ?? user.name,
        avatarUrl: userRow?.avatarUrl ?? null,
      })
    })
  })
}

main().catch((err) => {
  logger.error(err, 'Fatal startup error')
  process.exit(1)
})
