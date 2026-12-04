import type { TranslationKey } from '@/i18n'
import type { Translate } from './openapi'

const TAGS: Record<string, TranslationKey> = {
  Health: 'integrations.tag.health',
  Auth: 'integrations.tag.auth',
  Connections: 'integrations.tag.connections',
  Query: 'integrations.tag.query',
  'Saved Queries': 'integrations.tag.savedQueries',
  Copilot: 'integrations.tag.copilot',
  Sharing: 'integrations.tag.sharing',
  Settings: 'integrations.tag.settings',
  Admin: 'integrations.tag.admin',
  'API Client': 'integrations.tag.apiClient',
  Other: 'integrations.tag.other',
}

/** An OpenAPI tag in the user's language; an unknown one as it is. */
export function tagLabel(t: Translate, tag: string): string {
  const key = TAGS[tag]
  return key ? t(key) : tag
}
