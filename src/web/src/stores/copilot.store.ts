import { create } from 'zustand'
import { persist } from 'zustand/middleware'

/** A file attached to a message: `data` (base64) and `src` (an image's thumbnail) live in memory only. */
export type CopilotFile = {
  name: string
  size?: number | undefined
  type?: string | undefined
  data?: string | undefined
  src?: string | undefined
}

export type CopilotMessage = { role: 'user' | 'assistant'; content: string; files?: CopilotFile[] }

const withoutFileData = (messages: CopilotMessage[]): CopilotMessage[] =>
  messages.map((m) =>
    m.files ? { ...m, files: m.files.map(({ name, size, type }) => ({ name, size, type })) } : m,
  )

type CopilotState = {
  conversations: Record<string, CopilotMessage[]>
  /** The saved conversation each connection's messages belong to, once the server has created it. */
  conversationIds: Record<string, string>
  pendingExplain: string | null
  /** The panel is open — for this page only, never persisted. */
  open: boolean
}

export const useCopilotStore = create<CopilotState>()(
  persist(
    () => ({
      conversations: {} as Record<string, CopilotMessage[]>,
      conversationIds: {} as Record<string, string>,
      pendingExplain: null as string | null,
      open: false as boolean,
    }),
    {
      name: 'dblumi-copilot',
      version: 1,
      // The files themselves would fill the browser's storage: only their names are kept.
      partialize: (state) => ({
        conversations: Object.fromEntries(
          Object.entries(state.conversations).map(([id, msgs]) => [id, withoutFileData(msgs)]),
        ),
        conversationIds: state.conversationIds,
      }),
    },
  ),
)

export function setCopilotMessages(connectionId: string, messages: CopilotMessage[]) {
  useCopilotStore.setState((s) => ({
    conversations: { ...s.conversations, [connectionId]: messages },
  }))
}

/** Empties the panel for this connection: the next message starts a new saved conversation. */
export function clearCopilotConversation(connectionId: string) {
  useCopilotStore.setState((s) => {
    const { [connectionId]: _, ...rest } = s.conversations
    const { [connectionId]: __, ...ids } = s.conversationIds
    return { conversations: rest, conversationIds: ids }
  })
}

export function setCopilotConversationId(connectionId: string, conversationId: string) {
  useCopilotStore.setState((s) => ({
    conversationIds: { ...s.conversationIds, [connectionId]: conversationId },
  }))
}

/** Shows a saved conversation on this connection; it continues there. */
export function openCopilotConversation(connectionId: string, conversationId: string, messages: CopilotMessage[]) {
  useCopilotStore.setState((s) => ({
    conversations: { ...s.conversations, [connectionId]: messages },
    conversationIds: { ...s.conversationIds, [connectionId]: conversationId },
  }))
}

/** Saved conversations are gone (deleted): the panels showing them are emptied. */
export function forgetCopilotConversations(conversationIds: string[] | 'all') {
  useCopilotStore.setState((s) => {
    const gone = (id: string) => conversationIds === 'all' || conversationIds.includes(id)
    const conversations = { ...s.conversations }
    const ids: Record<string, string> = {}
    for (const [conn, id] of Object.entries(s.conversationIds)) {
      if (gone(id)) delete conversations[conn]
      else ids[conn] = id
    }
    return { conversations, conversationIds: ids }
  })
}

export function explainError(connectionId: string, message: string) {
  useCopilotStore.setState((s) => {
    const prev = s.conversations[connectionId] ?? []
    return {
      conversations: { ...s.conversations, [connectionId]: [...prev, { role: 'user' as const, content: message }] },
      pendingExplain: message,
    }
  })
}

export function clearPendingExplain() {
  useCopilotStore.setState({ pendingExplain: null })
}

export function setCopilotOpen(open: boolean) {
  useCopilotStore.setState({ open })
}
