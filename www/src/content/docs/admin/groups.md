---
title: Groups
---

Groups carry [permissions](/dblumi/features/permissions/): admin rights and data access are given to groups, never to one user at a time, and they add up across a user's groups.

## System groups

- **Administrators** — every right and full access to shared connections. Only an administrator changes its members.
- **Everyone** — every user belongs to it; its members can't be edited.

They can be renamed, not deleted.

## Creating a group

Users with the **Manage users** right go to **Administration › Groups** and click **New group**: a name, an optional description, a colour. Then give it rights and data access in **Administration › Permissions**.

## Members

Click the member count of a group to add users by name or email, or to remove them. A user's groups can also be set from **Administration › Users**, or come from your identity provider with [`OIDC_GROUPS_CLAIM`](/dblumi/self-hosting/auth-sso/).

## Sharing with a group

When sharing a connection, pick groups under **Groups**: each one gets **Full** access to the connection, which you can refine in **Administration › Permissions**. Removing a group from the share deletes all its permissions on that connection. Saved queries can be shared with groups too.

Deleting a group removes its memberships, rights and data permissions.