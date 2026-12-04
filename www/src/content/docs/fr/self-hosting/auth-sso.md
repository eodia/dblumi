---
title: Auth & SSO
---

dblumi supporte les comptes locaux et l'authentification unique par Keycloak (OpenID Connect).

## Authentification locale

Activee par defaut. Les utilisateurs s'inscrivent avec email et mot de passe.

Les utilisateurs peuvent changer leur mot de passe depuis le menu utilisateur dans la barre laterale. Pour activer le lien "Mot de passe oublie ?" sur la page de connexion, configurez le SMTP (voir [Variables d'environnement](/fr/self-hosting/environment-variables/#smtp-reinitialisation-de-mot-de-passe)).

## Keycloak (OIDC)

```env
BASE_URL=https://dblumi.example.com
KEYCLOAK_ISSUER=https://keycloak.example.com/realms/votre-realm
KEYCLOAK_CLIENT_ID=dblumi
KEYCLOAK_CLIENT_SECRET=votre-client-secret
```

- `KEYCLOAK_ISSUER` est l'adresse du realm, l'`issuer` de `<issuer>/.well-known/openid-configuration`. Jusqu'à Keycloak 16, elle a `/auth` avant `/realms`.
- Dans Keycloak, créez un client OpenID Connect avec *Client authentication* activé (confidentiel) et le flux standard, et donnez-lui l'URI de redirection `<BASE_URL>/api/v1/auth/keycloak/callback`. `BASE_URL` doit être l'adresse à laquelle les utilisateurs joignent dblumi.
- Le bouton **Keycloak** apparaît sur la page de connexion dès que les trois variables sont définies ; les comptes locaux restent utilisables à côté.
- Une première connexion crée un compte qui ne fait partie que du groupe **Tous** ; un administrateur l’ajoute à des groupes. Un compte local existant avec le même e-mail est rattaché, à condition que Keycloak indique l'e-mail comme vérifié.

### Groupes du fournisseur d’identité

Renseignez `OIDC_GROUPS_CLAIM` avec le nom d’un claim qui porte les groupes de l’utilisateur (par exemple `groups` ; dans Keycloak, ajoutez au client un mapper *Group Membership*). À chaque connexion, dblumi le lit dans userinfo, sinon dans l’ID token — un tableau ou une seule chaîne — et :

- rapproche chaque nom **par nom** d’un groupe dblumi existant ; le `/` initial (chemins de groupes Keycloak) est ignoré, les noms inconnus aussi, et aucun groupe n’est créé ;
- remplace les groupes personnalisés de l’utilisateur par ceux trouvés ;
- fait de l’utilisateur un administrateur si un nom correspond à `Administrateurs` — la synchronisation ne retire jamais un administrateur.

Sans la variable, les appartenances se gèrent dans dblumi seulement. Voir [Droits](/dblumi/fr/features/permissions/).
