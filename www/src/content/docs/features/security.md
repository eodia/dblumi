---
title: Security & Guardrails
---

dblumi is built with security as a first-class concern.

## Query guardrails

Before any destructive query runs, dblumi shows a confirmation modal with the risk level. See [SQL Editor → Safety guardrails](/features/sql-editor/#safety-guardrails) for the full breakdown.

## Credential storage

- Database passwords are encrypted with **AES-256-GCM**
- AI provider API keys are encrypted with **AES-256**
- API client secret variables and personal variable values are encrypted with **AES-256-GCM**, never sent back to the browser and masked in responses and history
- Credentials never leave your server

## Authentication

- Email/password with secure hashed storage (Argon2)
- OAuth/SSO: Keycloak (OIDC)
- JWT-based sessions with token revocation

## Password management

- **Change password** from the user menu (for local accounts, not OAuth)
- **Forgot password** with email reset link (requires SMTP configuration)
- Password strength indicator (weak / fair / strong)
- Reset tokens are hashed (SHA-256) and single-use, expiring after 1 hour
- All existing sessions are invalidated after a password change or reset

## Permissions

Users have no role: **groups** carry admin rights (create or manage connections, manage users or permissions, generate data) and data access per connection, database, schema or table — none, restricted, read, write or full — with column masking and row filters for restricted access. SQL from restricted users is parsed and checked before it runs, and refused when it can't be checked. See [Permissions](/dblumi/features/permissions/).

## Connection access control

Each connection can be private, shared with specific users (full access), or shared with groups (full access, refined in **Administration › Permissions**). Administrators see every shared connection, not other users' private ones.