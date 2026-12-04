import { useState } from 'react'
import { useQueries, useQuery, useMutation, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import {
  Shield, Users, Database, Pencil, Trash2, KeyRound,
  Loader2, Plus, UsersRound, X, ShieldCheck,
} from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogFooter,
} from '@/components/ui/dialog'
import { adminApi, ADMIN_GROUP_ID, ALL_GROUP_ID, type AdminUser, type Group } from '@/api/admin'
import { connectionsApi, type Connection } from '@/api/connections'
import { permissionsKey } from '@/api/permissions'
import { ConnectionModal } from '@/components/connections/ConnectionModal'
import { ComboboxChips } from '@/components/ui/combobox-chips'
import { SlideToConfirm } from '@/components/ui/slide-to-confirm'
import { DriverIcon } from '@/components/ui/driver-icon'
import { Skeleton } from '@/components/ui/skeleton'
import { useAuthStore } from '@/stores/auth.store'
import { useI18n } from '@/i18n'
import { adminAccessOf } from '@/lib/permissions'
import { cn } from '@/lib/utils'
import { GroupTile, KindChip, fail, useGroupName } from './admin-common'
import { PermissionsSection } from './PermissionsSection'
import { Tip } from '@/components/ui/tooltip'

function AdminRowSkeletons({ count = 6 }: { count?: number }) {
  return (
    <div className="divide-y divide-border-subtle">
      {[...Array(count)].map((_, i) => (
        <div key={i} className="flex items-center gap-3 px-4 py-3">
          <Skeleton className="h-8 w-8 rounded-full" />
          <div className="flex-1 space-y-1.5">
            <Skeleton className="h-3 w-1/3" />
            <Skeleton className="h-2.5 w-1/2" />
          </div>
          <Skeleton className="h-6 w-16 rounded-md" />
        </div>
      ))}
    </div>
  )
}

const GROUP_COLORS = ['#41cd2a', '#3b82f6', '#f59e0b', '#ef4444', '#8b5cf6', '#ec4899', '#14b8a6', '#f97316']
const ATTRIBUTE_KEY = /^[A-Za-z_][A-Za-z0-9_]{0,63}$/
const BUILTIN_ATTRIBUTES = ['id', 'email', 'name']

type Tab = 'groups' | 'users' | 'connections' | 'permissions'
type AttributeDraft = { key: string; value: string }

// ── User row ────────────────────────────────────
function UserRow({ user, groups, onEdit, onDelete, isSelf, canDelete }: {
  user: AdminUser; groups: Group[]; onEdit: () => void; onDelete: () => void; isSelf: boolean; canDelete: boolean
}) {
  const { t } = useI18n()
  const groupName = useGroupName()
  const custom = groups.filter((g) => g.kind === 'custom')
  return (
    <div className="flex items-center gap-3 px-4 py-3 border-b border-border-subtle hover:bg-surface-raised/50 transition-colors">
      <div className="h-8 w-8 rounded-full bg-primary/10 flex items-center justify-center text-sm font-bold text-primary flex-shrink-0">
        {user.name.charAt(0).toUpperCase()}
      </div>
      <div className="flex-1 min-w-0">
        <div className="flex items-center gap-2">
          <span className="text-sm font-medium truncate">{user.name}</span>
          {isSelf && <span className="text-[10px] text-text-muted bg-surface-overlay px-1.5 py-0.5 rounded">{t('admin.you')}</span>}
        </div>
        <span className="text-xs text-muted-foreground truncate block">{user.email}</span>
      </div>
      <div className="flex max-w-[45%] flex-wrap items-center justify-end gap-1">
        {user.isAdmin && (
          <span className="flex items-center gap-1 rounded border border-rose-500/30 bg-rose-500/15 px-1.5 py-0.5 text-[10px] font-bold uppercase tracking-widest text-rose-300 [[data-theme=light]_&]:border-rose-200 [[data-theme=light]_&]:bg-rose-50 [[data-theme=light]_&]:text-rose-700">
            <ShieldCheck className="h-3 w-3" />{t('user.admin')}
          </span>
        )}
        {custom.map((g) => (
          <span key={g.id} className="flex items-center gap-1 rounded border border-border-subtle bg-surface-overlay px-1.5 py-0.5 text-[10px] text-text-secondary">
            <span className="h-1.5 w-1.5 rounded-full" style={{ backgroundColor: g.color ?? '#71717A' }} />
            {groupName(g)}
          </span>
        ))}
        {!user.isAdmin && custom.length === 0 && <span className="text-[10px] text-text-muted">{t('admin.onlyAll')}</span>}
      </div>
      <div className="flex items-center gap-1">
        <Button variant="ghost" size="sm" className="h-7 w-7 p-0" aria-label={t('admin.editUser')} onClick={onEdit}><Pencil className="h-3.5 w-3.5" /></Button>
        {!isSelf && canDelete && (
          <Button variant="ghost" size="sm" className="h-7 w-7 p-0 text-destructive hover:text-destructive" aria-label={t('admin.deleteUser')} onClick={onDelete}><Trash2 className="h-3.5 w-3.5" /></Button>
        )}
      </div>
    </div>
  )
}

// ── Connection row ──────────────────────────────
function ConnectionRow({ conn, onEdit, onDelete }: {
  conn: Connection; onEdit: () => void; onDelete: () => void
}) {
  return (
    <div className="flex items-center gap-3 px-4 py-3 border-b border-border-subtle hover:bg-surface-raised/50 transition-colors">
      <DriverIcon driver={conn.driver} environment={conn.environment} />
      <div className="flex-1 min-w-0">
        <span className="text-sm font-medium truncate block">{conn.name}</span>
        <span className="text-xs text-muted-foreground font-mono truncate block">{conn.driver === 'http' ? conn.host : conn.database ? `${conn.database}@${conn.host}:${conn.port}` : `${conn.host}:${conn.port}`}</span>
      </div>
      {conn.environment && (
        <span className={cn('px-1.5 py-0.5 rounded text-[9px] font-bold uppercase tracking-widest border',
          conn.environment === 'prod' ? 'bg-destructive/15 text-destructive border-destructive/30' :
          conn.environment === 'staging' ? 'bg-warning/15 text-warning border-warning/30' :
          'bg-primary/15 text-primary border-primary/30'
        )}>{conn.environment}</span>
      )}
      <div className="flex items-center gap-1">
        <Button variant="ghost" size="sm" className="h-7 w-7 p-0" onClick={onEdit}><Pencil className="h-3.5 w-3.5" /></Button>
        <Button variant="ghost" size="sm" className="h-7 w-7 p-0 text-destructive hover:text-destructive" onClick={onDelete}><Trash2 className="h-3.5 w-3.5" /></Button>
      </div>
    </div>
  )
}

// ── Group row ───────────────────────────────────
function GroupRow({ group, onEdit, onDelete, onManageMembers }: {
  group: Group; onEdit: () => void; onDelete: () => void; onManageMembers: () => void
}) {
  const { t } = useI18n()
  const groupName = useGroupName()
  return (
    <div className="flex items-center gap-3 px-4 py-3 border-b border-border-subtle hover:bg-surface-raised/50 transition-colors">
      <GroupTile kind={group.kind} color={group.color} />
      <div className="flex-1 min-w-0">
        <div className="flex items-center gap-2">
          <span className="text-sm font-medium truncate">{groupName(group)}</span>
          <KindChip kind={group.kind} />
        </div>
        <span className="text-xs text-muted-foreground truncate block">
          {group.kind === 'all' ? t('group.all.help') : group.kind === 'admin' ? t('group.admin.help') : group.description}
        </span>
      </div>
      <Tip label={t('admin.groupMembers')}><button onClick={onManageMembers} className="flex items-center gap-1 px-2 py-1 rounded-md text-xs text-muted-foreground hover:text-foreground hover:bg-surface-overlay transition-colors">
        <Users className="h-3 w-3" />
        <span className="tabular-nums">{group.memberCount}</span>
      </button></Tip>
      <div className="flex items-center gap-1">
        <Button variant="ghost" size="sm" className="h-7 w-7 p-0" aria-label={t('admin.editGroup')} onClick={onEdit}><Pencil className="h-3.5 w-3.5" /></Button>
        {group.kind === 'custom' ? (
          <Button variant="ghost" size="sm" className="h-7 w-7 p-0 text-destructive hover:text-destructive" aria-label={t('admin.deleteGroup')} onClick={onDelete}><Trash2 className="h-3.5 w-3.5" /></Button>
        ) : (
          <span className="h-7 w-7" />
        )}
      </div>
    </div>
  )
}

/** Key/value lines: the user's attributes, read by the row policies as `{{user.key}}`. */
function AttributesEditor({ value, onChange }: { value: AttributeDraft[]; onChange: (v: AttributeDraft[]) => void }) {
  const { t } = useI18n()
  const patch = (i: number, p: Partial<AttributeDraft>) => onChange(value.map((a, j) => (j === i ? { ...a, ...p } : a)))
  return (
    <div className="space-y-1.5">
      {value.map((a, i) => {
        const bad = a.key !== '' && (!ATTRIBUTE_KEY.test(a.key) || BUILTIN_ATTRIBUTES.includes(a.key.toLowerCase()))
        return (
          <div key={i} className="flex items-center gap-1.5">
            <Input
              value={a.key}
              onChange={(e) => patch(i, { key: e.target.value })}
              placeholder={t('admin.attrKey')}
              aria-invalid={bad}
              className={cn('h-7 w-32 font-mono text-xs', bad && 'border-destructive')}
            />
            <Input value={a.value} onChange={(e) => patch(i, { value: e.target.value })} placeholder={t('admin.attrValue')} className="h-7 flex-1 text-xs" />
            <Button type="button" variant="ghost" size="sm" className="h-7 w-7 p-0 text-muted-foreground hover:text-destructive" aria-label={t('common.delete')} onClick={() => onChange(value.filter((_, j) => j !== i))}>
              <X className="h-3 w-3" />
            </Button>
          </div>
        )
      })}
      <Button type="button" variant="ghost" size="sm" className="h-6 gap-1 px-2 text-xs" onClick={() => onChange([...value, { key: '', value: '' }])}>
        <Plus className="h-3 w-3" />{t('admin.addAttribute')}
      </Button>
      <p className="text-[11px] text-text-muted">{t('admin.attributesHint')}</p>
    </div>
  )
}

// ── Main admin page ─────────────────────────────
export function AdminPage() {
  const { t } = useI18n()
  const groupName = useGroupName()
  const currentUser = useAuthStore((s) => s.user)
  const hydrate = useAuthStore((s) => s.hydrate)
  const qc = useQueryClient()

  // ── Users state ──
  const [editUser, setEditUser] = useState<AdminUser | null>(null)
  const [deleteUser, setDeleteUser] = useState<AdminUser | null>(null)
  const [editName, setEditName] = useState('')
  const [editEmail, setEditEmail] = useState('')
  const [editUserGroupIds, setEditUserGroupIds] = useState<string[]>([])
  const [editAttributes, setEditAttributes] = useState<AttributeDraft[]>([])

  // ── Groups state ──
  const [editGroup, setEditGroup] = useState<Group | null>(null)
  const [deleteGroup, setDeleteGroup] = useState<Group | null>(null)
  const [newGroupOpen, setNewGroupOpen] = useState(false)
  const [groupName_, setGroupName] = useState('')
  const [groupDesc, setGroupDesc] = useState('')
  const [groupColor, setGroupColor] = useState(GROUP_COLORS[0]!)
  const [membersGroupId, setMembersGroupId] = useState<string | null>(null)

  // ── Connections state ──
  const [editConn, setEditConn] = useState<Connection | undefined>()
  const [connModalOpen, setConnModalOpen] = useState(false)
  const [deleteConn, setDeleteConn] = useState<Connection | null>(null)

  const { data: connsData, isLoading: connsLoading } = useQuery({ queryKey: ['connections', 'all'], queryFn: connectionsApi.listAll })
  const connections = connsData?.connections ?? []
  const access = adminAccessOf(currentUser)
  const tabs: Tab[] = [
    ...(access.users ? (['groups', 'users'] as const) : []),
    ...(access.connections ? (['connections'] as const) : []),
    ...(access.permissions ? (['permissions'] as const) : []),
  ]
  const [chosenTab, setTab] = useState<Tab | null>(null)
  const tab: Tab | undefined = chosenTab && tabs.includes(chosenTab) ? chosenTab : tabs[0]

  // ── Queries ──
  const { data: usersData, isLoading: usersLoading } = useQuery({ queryKey: ['admin', 'users'], queryFn: adminApi.listUsers, enabled: access.users })
  const { data: groupsData, isLoading: groupsLoading } = useQuery({ queryKey: ['admin', 'groups'], queryFn: adminApi.listGroups, enabled: access.users })
  const allUsers = usersData?.users ?? []
  const allGroups = groupsData?.groups ?? []
  const storedGroups = allGroups.filter((g) => g.kind !== 'all')
  // Every stored membership, to show each user's groups.
  const memberLists = useQueries({
    queries: storedGroups.map((g) => ({
      queryKey: ['admin', 'group-members', g.id],
      queryFn: () => adminApi.listGroupMembers(g.id),
      enabled: access.users,
    })),
  })
  const groupsOfUser = new Map<string, Group[]>()
  storedGroups.forEach((g, i) => {
    for (const m of memberLists[i]?.data?.members ?? []) groupsOfUser.set(m.id, [...(groupsOfUser.get(m.id) ?? []), g])
  })

  const { data: membersData } = useQuery({
    queryKey: ['admin', 'group-members', membersGroupId],
    queryFn: () => adminApi.listGroupMembers(membersGroupId!),
    enabled: !!membersGroupId,
  })
  const { data: editUserGroupsData } = useQuery({
    queryKey: ['admin', 'user-groups', editUser?.id],
    queryFn: () => adminApi.getUserGroups(editUser!.id),
    enabled: !!editUser?.id,
  })
  const { data: editUserAttrsData } = useQuery({
    queryKey: ['admin', 'user-attributes', editUser?.id],
    queryFn: () => adminApi.getUserAttributes(editUser!.id),
    enabled: !!editUser?.id,
  })
  // Sync the loaded user groups and attributes into the form.
  const [userGroupsSynced, setUserGroupsSynced] = useState<string | null>(null)
  if (editUserGroupsData && editUser && userGroupsSynced !== editUser.id) {
    setEditUserGroupIds(editUserGroupsData.groups.map((g) => g.id))
    setUserGroupsSynced(editUser.id)
  }
  const [userAttrsSynced, setUserAttrsSynced] = useState<string | null>(null)
  if (editUserAttrsData && editUser && userAttrsSynced !== editUser.id) {
    setEditAttributes(editUserAttrsData.attributes.map((a) => ({ key: a.key, value: a.value })))
    setUserAttrsSynced(editUser.id)
  }

  const members = membersData?.members ?? []
  const invalidateGroups = () => {
    qc.invalidateQueries({ queryKey: ['admin'] })
    qc.invalidateQueries({ queryKey: permissionsKey })
  }

  // ── Mutations ──
  const updateUserMut = useMutation({
    mutationFn: async ({ id, data, groupIds, attributes }: {
      id: string; data: Parameters<typeof adminApi.updateUser>[1]; groupIds: string[]; attributes: Record<string, string>
    }) => {
      await adminApi.updateUser(id, data)
      await adminApi.setUserGroups(id, groupIds)
      await adminApi.setUserAttributes(id, attributes)
    },
    onSuccess: (_, { id }) => {
      invalidateGroups()
      toast.success(t('admin.userSaved'))
      setEditUser(null)
      setUserGroupsSynced(null)
      setUserAttrsSynced(null)
      if (id === currentUser?.id) void hydrate()
    },
    onError: fail,
  })
  const deleteUserMut = useMutation({
    mutationFn: (id: string) => adminApi.deleteUser(id),
    onSuccess: () => { invalidateGroups(); toast.success(t('admin.userDeleted')); setDeleteUser(null) },
    onError: fail,
  })
  const createGroupMut = useMutation({
    mutationFn: (data: { name: string; description?: string; color?: string }) => adminApi.createGroup(data),
    onSuccess: () => { invalidateGroups(); toast.success(t('admin.groupCreated')); setNewGroupOpen(false); setGroupName(''); setGroupDesc('') },
    onError: fail,
  })
  const updateGroupMut = useMutation({
    mutationFn: ({ id, data }: { id: string; data: Parameters<typeof adminApi.updateGroup>[1] }) => adminApi.updateGroup(id, data),
    onSuccess: () => { invalidateGroups(); toast.success(t('admin.groupSaved')); setEditGroup(null) },
    onError: fail,
  })
  const deleteGroupMut = useMutation({
    mutationFn: (id: string) => adminApi.deleteGroup(id),
    onSuccess: () => { invalidateGroups(); toast.success(t('admin.groupDeleted')); setDeleteGroup(null) },
    onError: fail,
  })
  const addMembersMut = useMutation({
    mutationFn: ({ groupId, userIds }: { groupId: string; userIds: string[] }) => adminApi.addGroupMembers(groupId, userIds),
    onSuccess: (_, { userIds }) => { invalidateGroups(); if (currentUser && userIds.includes(currentUser.id)) void hydrate() },
    onError: fail,
  })
  const removeMemberMut = useMutation({
    mutationFn: ({ groupId, userId }: { groupId: string; userId: string }) => adminApi.removeGroupMember(groupId, userId),
    onSuccess: (_, { userId }) => { invalidateGroups(); if (userId === currentUser?.id) void hydrate() },
    onError: fail,
  })
  const deleteConnMut = useMutation({
    mutationFn: (id: string) => connectionsApi.delete(id),
    onSuccess: () => { qc.invalidateQueries({ queryKey: ['connections'] }); qc.invalidateQueries({ queryKey: ['api-collections'] }); qc.invalidateQueries({ queryKey: permissionsKey }); setDeleteConn(null) },
    onError: fail,
  })

  const memberGroup = allGroups.find((g) => g.id === membersGroupId)
  // `Tous` lists everyone and can't be edited; only an administrator changes who is one.
  const membersEditable = !!memberGroup && memberGroup.kind !== 'all' && (memberGroup.kind !== 'admin' || !!currentUser?.isAdmin)
  const memberIds = new Set(members.map((m) => m.id))
  const nonMembers = allUsers.filter((u) => !memberIds.has(u.id))

  // A user's groups in the edit form: never `Tous`; `Administrateurs` only for an administrator.
  const editableGroups = allGroups.filter((g) => g.kind === 'custom' || (g.kind === 'admin' && currentUser?.isAdmin))
  const attributeErrors = editAttributes.some((a) => a.key.trim() !== '' && (!ATTRIBUTE_KEY.test(a.key.trim()) || BUILTIN_ATTRIBUTES.includes(a.key.trim().toLowerCase())))
  const saveUser = () => {
    if (!editUser) return
    let groupIds = editUserGroupIds.filter((id) => id !== ALL_GROUP_ID)
    if (!currentUser?.isAdmin) {
      // Keep the administrator membership as it is: only an administrator may change it.
      groupIds = groupIds.filter((id) => id !== ADMIN_GROUP_ID)
      if (editUser.isAdmin) groupIds.push(ADMIN_GROUP_ID)
    }
    const attributes: Record<string, string> = {}
    for (const a of editAttributes) if (a.key.trim()) attributes[a.key.trim()] = a.value
    updateUserMut.mutate({ id: editUser.id, data: { name: editName, email: editEmail }, groupIds, attributes })
  }

  const tabItems = {
    groups: { icon: UsersRound, label: t('admin.groups'), count: allGroups.length as number | undefined },
    users: { icon: Users, label: t('admin.users'), count: allUsers.length as number | undefined },
    connections: { icon: Database, label: t('admin.connections'), count: connections.length as number | undefined },
    permissions: { icon: KeyRound, label: t('perm.title'), count: undefined },
  }

  const colorPicker = (
    <div className="flex items-center gap-1.5">
      {GROUP_COLORS.map((c) => (
        <button key={c} type="button" onClick={() => setGroupColor(c)} aria-label={c}
          className={cn('w-6 h-6 rounded-full transition-all', groupColor === c ? 'ring-2 ring-foreground/60 ring-offset-2 ring-offset-card' : 'opacity-60 hover:opacity-100')}
          style={{ backgroundColor: c }} />
      ))}
    </div>
  )

  return (
    <div className="flex flex-col h-full bg-background overflow-hidden">
      {/* Header */}
      <div className="flex items-center gap-3 h-12 px-6 border-b border-border-subtle bg-surface flex-shrink-0">
        <Shield className="h-4 w-4 text-primary" />
        <h1 className="text-sm font-semibold">{t('admin.title')}</h1>
      </div>

      {/* Tab bar */}
      {tabs.length > 1 && (
        <div className="flex items-center gap-0 border-b border-border-subtle bg-surface flex-shrink-0">
          {tabs.map((id) => {
            const item = tabItems[id]
            return (
              <button key={id} onClick={() => setTab(id)}
                className={cn('flex items-center gap-2 px-5 py-2.5 text-xs font-medium border-b-2 transition-colors',
                  tab === id ? 'border-primary text-foreground' : 'border-transparent text-muted-foreground hover:text-foreground')}>
                <item.icon className="h-3.5 w-3.5" />
                {item.label}
                {item.count !== undefined && <span className="text-[10px] bg-surface-overlay px-1.5 py-0.5 rounded tabular-nums">{item.count}</span>}
              </button>
            )
          })}
        </div>
      )}

      {/* Content */}
      <div className={cn('flex-1 min-h-0', tab === 'permissions' ? 'flex flex-col overflow-hidden' : 'overflow-y-auto')}>
        {/* ── Groups tab ── */}
        {tab === 'groups' && (
          <div>
            <div className="flex items-center justify-end px-4 py-2 border-b border-border-subtle">
              <Button size="sm" className="h-7 text-xs gap-1" onClick={() => { setNewGroupOpen(true); setGroupName(''); setGroupDesc(''); setGroupColor(GROUP_COLORS[0]!) }}>
                <Plus className="h-3 w-3" />{t('admin.newGroup')}
              </Button>
            </div>
            {groupsLoading && (
              <>
                <div className="flex items-center gap-2 p-6 text-sm text-muted-foreground"><Loader2 className="h-4 w-4 animate-spin" />{t('common.loading')}</div>
                <AdminRowSkeletons />
              </>
            )}
            {allGroups.map((g) => (
              <GroupRow key={g.id} group={g}
                onEdit={() => { setEditGroup(g); setGroupName(g.name); setGroupDesc(g.description ?? ''); setGroupColor(g.color ?? GROUP_COLORS[0]!) }}
                onDelete={() => setDeleteGroup(g)}
                onManageMembers={() => setMembersGroupId(g.id)} />
            ))}
            {allGroups.length === 0 && !groupsLoading && <p className="p-6 text-sm text-muted-foreground">{t('admin.noGroups')}</p>}
          </div>
        )}

        {/* ── Users tab ── */}
        {tab === 'users' && (
          <div>
            {usersLoading && (
              <>
                <div className="flex items-center gap-2 p-6 text-sm text-muted-foreground"><Loader2 className="h-4 w-4 animate-spin" />{t('common.loading')}</div>
                <AdminRowSkeletons count={8} />
              </>
            )}
            {allUsers.map((u) => (
              <UserRow key={u.id} user={u} groups={groupsOfUser.get(u.id) ?? []} isSelf={u.id === currentUser?.id}
                canDelete={!u.isAdmin || !!currentUser?.isAdmin}
                onEdit={() => { setEditUser(u); setEditName(u.name); setEditEmail(u.email); setEditUserGroupIds([]); setEditAttributes([]); setUserGroupsSynced(null); setUserAttrsSynced(null) }}
                onDelete={() => setDeleteUser(u)} />
            ))}
            {allUsers.length === 0 && !usersLoading && <p className="p-6 text-sm text-muted-foreground">{t('admin.noUsers')}</p>}
          </div>
        )}

        {/* ── Connections tab ── */}
        {tab === 'connections' && (
          <div>
            <div className="flex items-center justify-end px-4 py-2 border-b border-border-subtle">
              <Button size="sm" className="h-7 text-xs gap-1" onClick={() => { setEditConn(undefined); setConnModalOpen(true) }}>
                <Database className="h-3 w-3" />{t('conn.new')}
              </Button>
            </div>
            {connsLoading && (
              <>
                <div className="flex items-center gap-2 p-6 text-sm text-muted-foreground"><Loader2 className="h-4 w-4 animate-spin" />{t('common.loading')}</div>
                <AdminRowSkeletons count={5} />
              </>
            )}
            {connections.map((conn) => (
              <ConnectionRow key={conn.id} conn={conn}
                onEdit={() => { setEditConn(conn); setConnModalOpen(true) }}
                onDelete={() => setDeleteConn(conn)} />
            ))}
          </div>
        )}

        {/* ── Permissions tab ── */}
        {tab === 'permissions' && <PermissionsSection />}
      </div>

      {/* ══ Dialogs ══ */}

      {/* Create group */}
      <Dialog open={newGroupOpen} onOpenChange={(o) => { if (!o) setNewGroupOpen(false) }}>
        <DialogContent className="sm:max-w-sm bg-card border-border-subtle">
          <DialogHeader><DialogTitle className="text-base">{t('admin.newGroup')}</DialogTitle></DialogHeader>
          <form onSubmit={(e) => { e.preventDefault(); createGroupMut.mutate({ name: groupName_, ...(groupDesc ? { description: groupDesc } : {}), color: groupColor }) }} className="space-y-4">
            <div className="space-y-2">
              <Label className="text-xs">{t('admin.groupName')}</Label>
              <Input value={groupName_} onChange={(e) => setGroupName(e.target.value)} className="h-8 text-sm" autoFocus />
            </div>
            <div className="space-y-2">
              <Label className="text-xs">{t('admin.groupDescription')}</Label>
              <Input value={groupDesc} onChange={(e) => setGroupDesc(e.target.value)} className="h-8 text-sm" />
            </div>
            {colorPicker}
            <p className="text-[11px] text-text-muted">{t('admin.newGroupHint')}</p>
            <DialogFooter>
              <Button type="button" variant="ghost" size="sm" onClick={() => setNewGroupOpen(false)}>{t('common.cancel')}</Button>
              <Button type="submit" size="sm" disabled={!groupName_.trim() || createGroupMut.isPending}>{t('sq.create')}</Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>

      {/* Edit group */}
      <Dialog open={editGroup !== null} onOpenChange={(o) => { if (!o) setEditGroup(null) }}>
        <DialogContent className="sm:max-w-sm bg-card border-border-subtle">
          <DialogHeader><DialogTitle className="text-base">{t('admin.editGroup')}</DialogTitle></DialogHeader>
          <form onSubmit={(e) => { e.preventDefault(); if (editGroup) updateGroupMut.mutate({ id: editGroup.id, data: { name: groupName_, ...(groupDesc ? { description: groupDesc } : {}), ...(editGroup.kind === 'custom' ? { color: groupColor } : {}) } }) }} className="space-y-4">
            <div className="space-y-2">
              <Label className="text-xs">{t('admin.groupName')}</Label>
              <Input value={groupName_} onChange={(e) => setGroupName(e.target.value)} className="h-8 text-sm" autoFocus />
            </div>
            <div className="space-y-2">
              <Label className="text-xs">{t('admin.groupDescription')}</Label>
              <Input value={groupDesc} onChange={(e) => setGroupDesc(e.target.value)} className="h-8 text-sm" />
            </div>
            {editGroup?.kind === 'custom' ? colorPicker : <p className="text-[11px] text-text-muted">{t('admin.systemGroupHint')}</p>}
            <DialogFooter>
              <Button type="button" variant="ghost" size="sm" onClick={() => setEditGroup(null)}>{t('common.cancel')}</Button>
              <Button type="submit" size="sm" disabled={!groupName_.trim() || updateGroupMut.isPending}>{t('sheet.save')}</Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>

      {/* Delete group */}
      <Dialog open={deleteGroup !== null} onOpenChange={(o) => { if (!o) setDeleteGroup(null) }}>
        <DialogContent className="sm:max-w-sm bg-card border-border-subtle">
          <DialogHeader><DialogTitle className="text-base">{t('admin.deleteGroup')}</DialogTitle></DialogHeader>
          <p className="text-sm text-muted-foreground">{t('admin.deleteGroupConfirm')}</p>
          <p className="text-sm font-semibold">{deleteGroup?.name}</p>
          <div className="pt-2">
            <SlideToConfirm label={t('admin.slideToDelete')} confirmLabel={t('common.delete')} variant="destructive"
              disabled={deleteGroupMut.isPending} onConfirm={() => deleteGroup && deleteGroupMut.mutate(deleteGroup.id)} />
          </div>
          <DialogFooter><Button variant="ghost" size="sm" onClick={() => setDeleteGroup(null)}>{t('common.cancel')}</Button></DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Manage group members */}
      <Dialog open={membersGroupId !== null} onOpenChange={(o) => { if (!o) setMembersGroupId(null) }}>
        <DialogContent className="sm:max-w-md bg-card border-border-subtle">
          <DialogHeader><DialogTitle className="text-base">{t('admin.groupMembers')} — {memberGroup ? groupName(memberGroup) : ''}</DialogTitle></DialogHeader>
          <div className="space-y-3">
            {memberGroup?.kind === 'all' && <p className="text-xs text-muted-foreground">{t('group.all.help')}</p>}
            {memberGroup?.kind === 'admin' && !currentUser?.isAdmin && <p className="text-xs text-muted-foreground">{t('admin.adminMembersReadOnly')}</p>}
            {membersEditable && (
              <ComboboxChips
                options={nonMembers.map((u) => ({ id: u.id, label: `${u.name} (${u.email})` }))}
                selected={[]}
                onChange={(ids) => { if (ids.length > 0 && membersGroupId) addMembersMut.mutate({ groupId: membersGroupId, userIds: ids }) }}
                placeholder={t('admin.addMembers')}
              />
            )}
            <div className="max-h-60 overflow-y-auto border border-border-subtle rounded-md divide-y divide-border-subtle">
              {members.map((m) => (
                <div key={m.id} className="flex items-center gap-2 px-3 py-2 text-xs">
                  <div className="h-6 w-6 rounded-full bg-primary/10 flex items-center justify-center text-[10px] font-bold text-primary flex-shrink-0">{m.name.charAt(0).toUpperCase()}</div>
                  <span className="flex-1 truncate">{m.name}</span>
                  <span className="text-text-muted truncate">{m.email}</span>
                  {membersEditable && !(memberGroup?.kind === 'admin' && m.id === currentUser?.id) && (
                    <Button variant="ghost" size="sm" className="h-6 w-6 p-0 text-destructive hover:text-destructive" aria-label={t('admin.removeMember')}
                      onClick={() => membersGroupId && removeMemberMut.mutate({ groupId: membersGroupId, userId: m.id })}>
                      <X className="h-3 w-3" />
                    </Button>
                  )}
                </div>
              ))}
              {members.length === 0 && <p className="px-3 py-4 text-xs text-muted-foreground text-center">{t('admin.noUsers')}</p>}
            </div>
          </div>
          <DialogFooter><Button variant="ghost" size="sm" onClick={() => setMembersGroupId(null)}>{t('common.close')}</Button></DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Edit user */}
      <Dialog open={editUser !== null} onOpenChange={(o) => { if (!o) setEditUser(null) }}>
        <DialogContent className="sm:max-w-md bg-card border-border-subtle">
          <DialogHeader><DialogTitle className="text-base">{t('admin.editUser')}</DialogTitle></DialogHeader>
          <form onSubmit={(e) => { e.preventDefault(); saveUser() }} className="space-y-4">
            <div className="space-y-2"><Label className="text-xs">{t('auth.register.name')}</Label><Input value={editName} onChange={(e) => setEditName(e.target.value)} className="h-8 text-sm" /></div>
            <div className="space-y-2"><Label className="text-xs">Email</Label><Input value={editEmail} onChange={(e) => setEditEmail(e.target.value)} type="email" className="h-8 text-sm" /></div>
            <div className="space-y-2">
              <Label className="text-xs">{t('admin.groups')}</Label>
              <ComboboxChips
                options={editableGroups.map((g) => ({ id: g.id, label: groupName(g), color: g.color ?? (g.kind === 'admin' ? '#f43f5e' : undefined) }))}
                selected={editUserGroupIds.filter((id) => editableGroups.some((g) => g.id === id))}
                onChange={setEditUserGroupIds}
                placeholder={t('admin.addGroups')}
              />
              <p className="text-[11px] text-text-muted">{currentUser?.isAdmin ? t('admin.userGroupsHint') : t('admin.userGroupsHintNoAdmin')}</p>
            </div>
            <div className="space-y-2">
              <Label className="text-xs">{t('admin.attributes')}</Label>
              <AttributesEditor value={editAttributes} onChange={setEditAttributes} />
            </div>
            <DialogFooter>
              <Button type="button" variant="ghost" size="sm" onClick={() => setEditUser(null)}>{t('common.cancel')}</Button>
              <Button type="submit" size="sm" disabled={updateUserMut.isPending || attributeErrors}>{t('sheet.save')}</Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>

      {/* Delete user */}
      <Dialog open={deleteUser !== null} onOpenChange={(o) => { if (!o) setDeleteUser(null) }}>
        <DialogContent className="sm:max-w-sm bg-card border-border-subtle">
          <DialogHeader><DialogTitle className="text-base">{t('admin.deleteUser')}</DialogTitle></DialogHeader>
          <p className="text-sm text-muted-foreground">{t('admin.deleteUserConfirm')}</p>
          <p className="text-sm font-semibold">{deleteUser?.name} ({deleteUser?.email})</p>
          <div className="pt-2">
            <SlideToConfirm label={t('admin.slideToDelete')} confirmLabel={t('common.delete')} variant="destructive"
              disabled={deleteUserMut.isPending} onConfirm={() => deleteUser && deleteUserMut.mutate(deleteUser.id)} />
          </div>
          <DialogFooter><Button variant="ghost" size="sm" onClick={() => setDeleteUser(null)}>{t('common.cancel')}</Button></DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Delete connection */}
      <Dialog open={deleteConn !== null} onOpenChange={(o) => { if (!o) setDeleteConn(null) }}>
        <DialogContent className="sm:max-w-sm bg-card border-border-subtle">
          <DialogHeader><DialogTitle className="text-base">{t('conn.delete')}</DialogTitle></DialogHeader>
          <p className="text-sm text-muted-foreground">{t('conn.deleteConfirm')}</p>
          <p className="text-sm font-semibold">{deleteConn?.name}</p>
          <div className="pt-2">
            <SlideToConfirm label={t('admin.slideToDelete')} confirmLabel={t('common.delete')} variant="destructive"
              disabled={deleteConnMut.isPending} onConfirm={() => deleteConn && deleteConnMut.mutate(deleteConn.id)} />
          </div>
          <DialogFooter><Button variant="ghost" size="sm" onClick={() => setDeleteConn(null)}>{t('common.cancel')}</Button></DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Connection modal */}
      <ConnectionModal key={editConn?.id ?? 'new'} open={connModalOpen}
        onClose={() => { setConnModalOpen(false); setEditConn(undefined) }} editing={editConn} />
    </div>
  )
}
