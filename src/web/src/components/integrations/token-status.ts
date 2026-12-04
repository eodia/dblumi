import type { IntegrationToken } from '@/api/tokens'

export type TokenStatus = 'active' | 'expiring' | 'expired'

const DAY = 86_400_000

/** Expired, expiring within `soonDays`, or active. Revoked tokens are not listed by the server. */
export function tokenStatus(token: Pick<IntegrationToken, 'expired' | 'expiresAt'>, now: number, soonDays = 7): TokenStatus {
  if (token.expired) return 'expired'
  if (!token.expiresAt) return 'active'
  const at = Date.parse(token.expiresAt)
  if (Number.isNaN(at)) return 'active'
  if (at <= now) return 'expired'
  return at - now <= soonDays * DAY ? 'expiring' : 'active'
}

/** The expiry a creation with `days` gives, from `now` (null: never). */
export function expiryDate(days: number | null, now: number): Date | null {
  return days === null ? null : new Date(now + days * DAY)
}
