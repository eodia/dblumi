import { create } from 'zustand'

/** What the « API & MCP » page shows. */
export type IntegrationsSelection =
  | { readonly kind: 'tokens' }
  | { readonly kind: 'start' }
  | { readonly kind: 'endpoint'; readonly id: string }
  | { readonly kind: 'mcp' }
  | { readonly kind: 'mcp-tool'; readonly name: string }

export const selectionKey = (s: IntegrationsSelection): string =>
  s.kind === 'endpoint' ? `ep:${s.id}` : s.kind === 'mcp-tool' ? `tool:${s.name}` : s.kind

export const useIntegrationsStore = create<{ selection: IntegrationsSelection; creating: boolean }>()(() => ({
  selection: { kind: 'tokens' },
  creating: false,
}))

export function selectIntegrations(selection: IntegrationsSelection) {
  useIntegrationsStore.setState({ selection })
}

/** Opens the token creation dialog, on the tokens section where the new token will show. */
export function setCreatingToken(creating: boolean) {
  useIntegrationsStore.setState(creating ? { creating, selection: { kind: 'tokens' } } : { creating })
}
