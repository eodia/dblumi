---
title: Auth & SSO
---

dblumi supports local accounts and single sign-on through Keycloak (OpenID Connect).

## Local authentication

Enabled by default. Users register with email and password.

Users can change their password from the user menu in the sidebar. To enable the "Forgot password?" flow on the login page, configure SMTP (see [Environment variables](/self-hosting/environment-variables/#smtp-password-reset)).

## Keycloak (OIDC)

```env
BASE_URL=https://dblumi.example.com
KEYCLOAK_ISSUER=https://keycloak.example.com/realms/your-realm
KEYCLOAK_CLIENT_ID=dblumi
KEYCLOAK_CLIENT_SECRET=your-client-secret
```

- `KEYCLOAK_ISSUER` is the realm's address, the `issuer` of `<issuer>/.well-known/openid-configuration`. Up to Keycloak 16, it has `/auth` before `/realms`.
- In Keycloak, create an OpenID Connect client with *Client authentication* on (confidential) and the standard flow, and give it the redirect URI `<BASE_URL>/api/v1/auth/keycloak/callback`. `BASE_URL` must be the address users reach dblumi at.
- The **Keycloak** button shows on the login page once the three variables are set; local accounts keep working beside it.
- A first sign-in creates an account that only belongs to the **Everyone** group; an administrator adds it to groups. An existing local account with the same email is linked, provided Keycloak marks the email as verified.

### Groups from the identity provider

Set `OIDC_GROUPS_CLAIM` to the name of a claim holding the user's groups (e.g. `groups`; in Keycloak, add a *Group Membership* mapper to the client). On every sign-in, dblumi reads it from userinfo, or else from the ID token — an array or a single string — and:

- matches each name **by name** to an existing dblumi group; a leading `/` (Keycloak group paths) is ignored, unknown names are skipped, and groups are never created;
- replaces the user's custom group memberships with the matched ones;
- makes the user an administrator if a name matches `Administrateurs`, the **Administrators** group — sync never removes an administrator.

Unset, group memberships are managed in dblumi only. See [Permissions](/dblumi/features/permissions/).