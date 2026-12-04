import { api } from './client'

export type TokenSurface = 'api' | 'mcp'

export type IntegrationToken = {
  id: string
  name: string
  /** First characters of the token, to tell it apart. */
  prefix: string
  surfaces: TokenSurface[]
  createdAt: string
  lastUsedAt: string | null
  expiresAt: string | null
  expired: boolean
}

export type CreateTokenInput = {
  name: string
  surfaces: TokenSurface[]
  expiresDays: number | null
}

export const tokensApi = {
  list: () => api.get<{ tokens: IntegrationToken[] }>('/me/tokens'),
  /** The token itself is only returned here, once. */
  create: (input: CreateTokenInput) => api.post<{ id: string; token: string }>('/me/tokens', input),
  revoke: (id: string) => api.del<void>(`/me/tokens/${id}`),
}
