---
title: Variables d'environnement
---

## Essentielles

| Variable | Obligatoire | Defaut | Description |
|----------|-------------|--------|-------------|
| `JWT_SECRET` | Oui | — | Signe les jetons de session : 32 caractères au moins (`openssl rand -base64 48`). Le changer déconnecte tout le monde |
| `DBLUMI_ENCRYPTION_KEY` | Oui | — | Chiffre les mots de passe des connexions : 64 caractères hexadécimaux (`openssl rand -hex 32`). Conservez-la : sans elle, les mots de passe enregistrés sont perdus |
| `BASE_URL` | Non | `http://localhost:3000` | L'adresse publique de dblumi, telle que la tapent les utilisateurs : liens des e-mails et adresse de retour Keycloak |
| `PORT` | Non | `3000` | Port d'écoute du serveur |
| `LOG_LEVEL` | Non | `info` | `fatal`, `error`, `warn`, `info`, `debug` ou `trace` |
| `SQLITE_ALLOWED_DIR` | Non | — | Si définie, les connexions SQLite n'ouvrent que des fichiers de ce répertoire. La base de dblumi elle-même est toujours refusée |
| `DBLUMI_SSH_BIN` | Non | `ssh` | Le client OpenSSH des [tunnels SSH](/dblumi/fr/guides/first-connection/#tunnel-ssh). Indiquez un chemin complet si `ssh` n'est pas dans le `PATH`. L'image Docker l'inclut |
| `NODE_ENV` | Non | — | `production` (posée par l'image Docker) retire l'autorisation CORS du serveur de dev Vite |
| `DBLUMI_PUBLIC_DIR` | Non | `src/web/dist` | Le client web compilé (`/app/public` dans l'image Docker) |
| `QUERY_HISTORY_LIMIT` | Non | `5000` | Entrées d'historique des requêtes gardées par utilisateur (les plus anciennes partent d'abord). `0` coupe l'enregistrement |

L'image Docker garde ses données dans le volume `/data` : `DATABASE_PATH=/data/dblumi.db`.

## Base du catalogue

dblumi garde ses propres données (utilisateurs, connexions, requêtes enregistrées…) dans un fichier SQLite par défaut. Définissez `DATABASE_URL` pour les garder dans PostgreSQL : un conteneur à côté de dblumi, ou un serveur de votre entreprise.

| Variable | Défaut | Rôle |
|----------|--------|------|
| `DATABASE_PATH` | `./data/dblumi.db` | le catalogue SQLite, sans `DATABASE_URL` |
| `DATABASE_URL` | — (SQLite) | une base PostgreSQL 16+ à vous : `postgres://utilisateur:motdepasse@hote:5432/dblumi`. Avec `docker-compose.postgres.yml` : le conteneur `db` |
| `POSTGRES_USER` | `dblumi` | `docker-compose.postgres.yml` seulement : rôle PostgreSQL |
| `POSTGRES_PASSWORD` | — (obligatoire) | `docker-compose.postgres.yml` seulement : son mot de passe (lettres et chiffres, ou encodé pour une URL) |
| `POSTGRES_DB` | `dblumi` | `docker-compose.postgres.yml` seulement : base PostgreSQL |
| `POSTGRES_PORT` | `5432` | `docker-compose.postgres.yml` seulement : port publié sur 127.0.0.1 |

`DATABASE_URL` accepte `sslmode` : `disable`, `prefer` (par défaut) et `require` chiffrent sans vérifier le certificat, comme libpq ; `verify-ca` et `verify-full` le vérifient avec les certificats du système et `sslrootcert` (un fichier PEM). Les tables sont créées au démarrage. Pour passer un catalogue SQLite existant dans un PostgreSQL vide : `dblumi-server import-sqlite [chemin]`, `DATABASE_URL` définie.

## Authentification

| Variable | Obligatoire | Description |
|----------|-------------|-------------|
| `KEYCLOAK_ISSUER` | Non | L'adresse du realm : `https://keycloak.example.com/realms/<realm>` (avec `/auth` avant `/realms` jusqu'à Keycloak 16) |
| `KEYCLOAK_CLIENT_ID` | Non | L'identifiant du client |
| `KEYCLOAK_CLIENT_SECRET` | Non | Le secret du client |
| `OIDC_GROUPS_CLAIM` | Non | Nom du claim qui porte les groupes de l’utilisateur (par exemple `groups`). Chaque connexion remplace ses groupes personnalisés par les groupes dblumi de mêmes noms. Sans la variable, les appartenances ne changent pas. Voir [Groupes du fournisseur d’identité](/dblumi/fr/self-hosting/auth-sso/#groupes-du-fournisseur-didentité) |

La connexion Keycloak apparaît quand les trois sont définies. Voir [Auth & SSO](/dblumi/fr/self-hosting/auth-sso/#keycloak-oidc).

## Copilot IA

| Variable | Obligatoire | Defaut | Description |
|----------|-------------|--------|-------------|
| `AI_PROVIDER` | Non | `anthropic` si `ANTHROPIC_API_KEY` est definie, sinon `openai` si `OPENAI_API_KEY` l'est, sinon `none` | `anthropic`, `openai`, `mistral`, `openai-compatible` ou `none` |
| `AI_API_KEY` | Non | `ANTHROPIC_API_KEY`, sinon `OPENAI_API_KEY` | La cle du fournisseur. Sans cle, le copilote est desactive |
| `AI_MODEL` | Non | `claude-sonnet-5-5` (Anthropic), `mistral-large-latest` (Mistral), `gpt-4.1` (les autres) | Le modele |
| `AI_BASE_URL` | Pour `openai-compatible` | L'adresse du fournisseur | Ce qui precede `/chat/completions` (Azure OpenAI, une passerelle, Ollama…) ; pour `anthropic`, ce qui precede `/v1/messages` |
| `AI_HOURLY_QUOTA` | Non | — (illimite) | Messages du copilote par personne et par heure |
| `AI_PROVIDER_SSL_VERIFY` | Non | `true` | Mettre a `false` pour desactiver la verification des certificats TLS lors des appels au provider IA (proxy d'entreprise ou passerelle interne auto-signes). N'affecte que le copilot, pas les connexions aux bases |
| `ANTHROPIC_API_KEY` | Non | — | Repli de `AI_API_KEY` ; seule, choisit `anthropic` |
| `OPENAI_API_KEY` | Non | — | Repli de `AI_API_KEY` ; seule, choisit `openai` |

`OLLAMA_*`, `AZURE_OPENAI_*`, `MISTRAL_API_KEY` et les variables `*_MODEL` ne sont plus lues depuis la v0.2.4 — voir [Copilot IA › Migrer depuis la v0.2.3](/dblumi/fr/features/ai-copilot/#migrer-depuis-la-v023).

## Tâches planifiées

| Variable | Défaut | Rôle |
|----------|--------|------|
| `BACKUP_DIR` | `backups` à côté de `DATABASE_PATH` (`/data/backups` dans l'image Docker) | le dossier des [sauvegardes planifiées](/dblumi/fr/features/scheduled-tasks/). Gardez-le sur un volume |
| `TASKS_WORKER` | `true` | `false` empêche ce processus d'exécuter les tâches planifiées (l'API les gère toujours). Avec plusieurs réplicas, chaque tâche due ne s'exécute qu'une fois |

## SMTP (reinitialisation de mot de passe)

Requis uniquement pour la fonctionnalite "Mot de passe oublie ?". Sans SMTP, les utilisateurs peuvent changer leur mot de passe depuis le menu de leur profil (une fois connectes).

| Variable | Obligatoire | Defaut | Description |
|----------|-------------|--------|-------------|
| `SMTP_HOST` | Non | — | Nom d'hote du serveur SMTP |
| `SMTP_PORT` | Non | `587` | Port du serveur SMTP |
| `SMTP_USER` | Non | — | Nom d'utilisateur SMTP |
| `SMTP_PASS` | Non | — | Mot de passe SMTP |
| `SMTP_FROM` | Non | — | Adresse email de l'expediteur (ex : `noreply@votre-domaine.com`) |

Exemple avec Gmail :

```env
SMTP_HOST=smtp.gmail.com
SMTP_PORT=587
SMTP_USER=votre-email@gmail.com
SMTP_PASS=votre-mot-de-passe-application
SMTP_FROM=votre-email@gmail.com
```
