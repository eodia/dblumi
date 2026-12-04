import { describe, it, expect } from 'vitest'
import type { Connection } from '@/api/connections'
import { supportsSsh } from '@/lib/drivers'
import { initialSshForm, sshPayload } from './SshSection'

const stored = { sshEnabled: true, sshHost: 'bastion', sshPort: 2222, sshUser: 'deploy', sshAuth: 'key', sshHasKey: true } as Connection

describe('sshPayload', () => {
  it('sends only the secrets that were typed, so stored ones are kept', () => {
    const form = initialSshForm(stored)
    expect(sshPayload(form, true, stored)).toEqual({ sshEnabled: true, sshHost: 'bastion', sshPort: 2222, sshUser: 'deploy', sshAuth: 'key' })
    expect(sshPayload({ ...form, privateKey: 'KEY', passphrase: 'pp', password: 'ignored' }, true, stored)).toMatchObject({
      sshPrivateKey: 'KEY',
      sshPassphrase: 'pp',
    })
    expect(sshPayload({ ...form, auth: 'password', password: 'pw' }, true, stored)).not.toHaveProperty('sshPrivateKey')
  })

  it('switches the tunnel off when disabled or unsupported', () => {
    expect(sshPayload(initialSshForm(), true)).toEqual({})
    expect(sshPayload({ ...initialSshForm(stored), enabled: false }, true, stored)).toEqual({ sshEnabled: false })
    expect(sshPayload(initialSshForm(stored), false, stored)).toEqual({ sshEnabled: false })
  })
})

describe('supportsSsh', () => {
  it('excludes files, cloud endpoints and MongoDB URIs', () => {
    expect(supportsSsh('postgresql', 'db')).toBe(true)
    expect(supportsSsh('sqlite', '')).toBe(false)
    expect(supportsSsh('snowflake', 'org-acct')).toBe(false)
    expect(supportsSsh('mongodb', 'mongodb+srv://cluster/x')).toBe(false)
    expect(supportsSsh('mongodb', 'mongo.internal')).toBe(true)
  })
})
