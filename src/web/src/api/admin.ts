import { api } from './client'
import type { GroupKind } from './permissions'

export type AdminUser = {
  id: string
  email: string
  name: string
  isAdmin: boolean
  avatarUrl: string | null
  language: string | null
  createdAt: string
  updatedAt: string
}

export type Group = {
  id: string
  name: string
  description: string | null
  color: string | null
  kind: GroupKind
  memberCount: number
  createdAt: string
  updatedAt: string
}

export const ADMIN_GROUP_ID = 'grp-admin'
export const ALL_GROUP_ID = 'grp-all'

export type GroupMember = {
  id: string
  email: string
  name: string
  avatarUrl: string | null
}

export type UserAttribute = { key: string; value: string; source: string }

export const adminApi = {
  // Users
  listUsers: () => api.get<{ users: AdminUser[] }>('/admin/users'),
  updateUser: (id: string, data: { name?: string; email?: string }) =>
    api.patch<{ user: AdminUser }>(`/admin/users/${id}`, data),
  getUserAttributes: (id: string) =>
    api.get<{ attributes: UserAttribute[] }>(`/admin/users/${id}/attributes`),
  setUserAttributes: (id: string, attributes: Record<string, string>) =>
    api.put<{ success: true }>(`/admin/users/${id}/attributes`, { attributes }),
  deleteUser: (id: string) => api.del<void>(`/admin/users/${id}`),

  // Groups
  listGroups: () => api.get<{ groups: Group[] }>('/admin/groups'),
  createGroup: (data: { name: string; description?: string; color?: string }) =>
    api.post<{ group: Group }>('/admin/groups', data),
  updateGroup: (id: string, data: { name?: string; description?: string; color?: string }) =>
    api.patch<{ group: Group }>(`/admin/groups/${id}`, data),
  deleteGroup: (id: string) => api.del<void>(`/admin/groups/${id}`),
  listGroupMembers: (id: string) => api.get<{ members: GroupMember[] }>(`/admin/groups/${id}/members`),
  addGroupMembers: (id: string, userIds: string[]) =>
    api.post<void>(`/admin/groups/${id}/members`, { userIds }),
  removeGroupMember: (id: string, userId: string) =>
    api.del<void>(`/admin/groups/${id}/members/${userId}`),

  // User groups
  getUserGroups: (userId: string) =>
    api.get<{ groups: Array<{ id: string; name: string; color: string | null; kind: GroupKind }> }>(`/admin/users/${userId}/groups`),
  setUserGroups: (userId: string, groupIds: string[]) =>
    api.put<{ groupIds: string[] }>(`/admin/users/${userId}/groups`, { groupIds }),
}
