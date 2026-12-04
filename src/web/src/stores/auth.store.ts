import { create } from 'zustand'
import { authApi, type User } from '../api/auth'
import { ApiError, setUnauthorizedHandler } from '../api/client'

type AuthState = {
  user: User | null
  hydrated: boolean
  /** The session ended on its own (inactivity, revoked token): the login page says so. */
  sessionExpired: boolean
  /** Asks the server whether the session is still alive, back on the tab. */
  checkSession: () => Promise<void>
  hydrate: () => Promise<void>
  login: (email: string, password: string) => Promise<void>
  register: (name: string, email: string, password: string, language?: string) => Promise<void>
  logout: () => Promise<void>
  setLanguage: (language: string) => Promise<void>
  changePassword: (currentPassword: string, newPassword: string) => Promise<void>
}

export const useAuthStore = create<AuthState>((set, get) => ({
  user: null,
  hydrated: false,
  sessionExpired: false,

  checkSession: async () => {
    if (!get().user) return
    try {
      await authApi.me()
    } catch (err) {
      if (err instanceof ApiError && err.status === 401) expire()
    }
  },

  hydrate: async () => {
    try {
      const { user } = await authApi.me()
      set({ user, hydrated: true })
    } catch {
      set({ user: null, hydrated: true })
    }
  },

  login: async (email, password) => {
    const { user } = await authApi.login({ email, password })
    set({ user, sessionExpired: false })
  },

  register: async (name, email, password, language) => {
    const payload: Parameters<typeof authApi.register>[0] = { name, email, password }
    if (language) payload.language = language
    const { user } = await authApi.register(payload)
    set({ user })
  },

  logout: async () => {
    await authApi.logout()
    set({ user: null })
  },

  setLanguage: async (language) => {
    await authApi.updateLanguage(language)
    const { user } = get()
    if (user) set({ user: { ...user, language } })
  },

  changePassword: async (currentPassword, newPassword) => {
    await authApi.changePassword(currentPassword, newPassword)
  },
}))

function expire() {
  if (useAuthStore.getState().user) useAuthStore.setState({ user: null, sessionExpired: true })
}

setUnauthorizedHandler(expire)
