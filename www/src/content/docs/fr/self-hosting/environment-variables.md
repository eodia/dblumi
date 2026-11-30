---
title: Variables d'environnement
---

## Essentielles

| Variable | Obligatoire | Defaut | Description |
|----------|-------------|--------|-------------|
| `JWT_SECRET` | Oui | — | Cle secrete pour la signature des tokens JWT. Utilisez une longue chaine aleatoire. |
| `PORT` | Non | `3000` | Port d'ecoute du serveur |
| `DATA_DIR` | Non | `./data` | Repertoire pour la base SQLite et les identifiants chiffres |

## Authentification

| Variable | Obligatoire | Description |
|----------|-------------|-------------|
| `GITHUB_CLIENT_ID` | Non | ID client de l'app OAuth GitHub |
| `GITHUB_CLIENT_SECRET` | Non | Secret client de l'app OAuth GitHub |
| `GOOGLE_CLIENT_ID` | Non | ID client OAuth Google |
| `GOOGLE_CLIENT_SECRET` | Non | Secret client OAuth Google |
| `KEYCLOAK_URL` | Non | URL de base Keycloak |
| `KEYCLOAK_REALM` | Non | Realm Keycloak |
| `KEYCLOAK_CLIENT_ID` | Non | ID client Keycloak |
| `KEYCLOAK_CLIENT_SECRET` | Non | Secret client Keycloak |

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
