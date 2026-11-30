import { useQuery } from '@tanstack/react-query'
import { api } from './client'

export type CopilotInfo = {
  provider: 'anthropic' | 'openai' | 'mistral' | 'openai-compatible' | 'none'
  model: string
  enabled: boolean
  hourlyQuota: number | null
}

export const settingsApi = {
  getCopilotInfo: () => api.get<CopilotInfo>('/settings/copilot-info'),
  getAuthProviders: () => api.get<{ keycloak: boolean; github: boolean; google: boolean; smtpConfigured: boolean }>('/settings/auth-providers'),
}

/** The instance's AI configuration — the copilot's buttons are hidden while it is off. */
export function useCopilotInfo() {
  return useQuery({
    queryKey: ['copilot-info'],
    queryFn: settingsApi.getCopilotInfo,
    staleTime: Infinity,
  })
}
