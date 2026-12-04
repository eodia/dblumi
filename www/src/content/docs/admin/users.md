---
title: User management
---

Users with the **Manage users** right (administrators have it) manage everyone from **Administration › Users** (user menu, top right).

## Actions

- **View** every registered user, with an **Administrator** badge and the groups they belong to
- **Edit** a user's name, email, [groups](/dblumi/admin/groups/) and **attributes**
- **Delete** a user and revoke their sessions

Users no longer have a role: what they can do comes from their groups. See [Permissions](/dblumi/features/permissions/).

## Administrators

A user is an administrator when they belong to the **Administrators** group: add them to it from the user's groups, or from the group's members. Only an administrator can make or unmake one, and only an administrator can delete one. The first account of a new install is an administrator.

## Attributes

Attributes are free key/value pairs (`region` = `EU`) that [row filters](/dblumi/features/permissions/#rows) read as `{{user.region}}`. Keys start with a letter or `_`, hold letters, digits and `_`, and can't be `id`, `email` or `name`, which always exist. A value with commas counts as several values.

## Inviting users

Currently, users self-register or sign in with [SSO](/dblumi/self-hosting/auth-sso/). A new user only belongs to **Everyone** until you add them to groups — or until SSO does it with `OIDC_GROUPS_CLAIM`.