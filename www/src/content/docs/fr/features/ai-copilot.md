---
title: Copilot IA
---

dblumi inclut un assistant IA capable de generer, expliquer et optimiser les requetes SQL.

## Fournisseurs supportes

| `AI_PROVIDER` | Ce qu'il joint |
|---------------|----------------|
| `anthropic` | Anthropic — tous les modeles Claude |
| `openai` | OpenAI — tous les modeles GPT |
| `mistral` | Mistral — tous les modeles servis par l'API Mistral |
| `openai-compatible` | Tout serveur qui parle l'API d'OpenAI : Azure OpenAI, une passerelle d'entreprise, un modele local (Ollama, vLLM…) |
| `none` | Rien : le copilote est desactive |

Utilisez votre propre cle API — ou fonctionnez entierement hors-ligne avec un modele local. dblumi ne fait jamais transiter vos requetes par un proxy.

## Ce que le copilote peut faire

- **Generer du SQL** a partir d'une description en langage naturel
- **Expliquer** une requete en termes simples
- **Optimiser** une requete lente
- **Repondre aux questions** sur votre schema
- **Associer les colonnes** lors de l'import d'un fichier dans une table existante

![Le Copilot IA genere une requete SQL a partir d'une description en langage naturel](/dblumi/images/feature-ai.png)

## Connaissance du contexte

Le copilote connait votre requete actuelle, la table active et le schema de votre base de donnees — ses suggestions sont donc pertinentes pour votre modele de donnees reel.

## Configuration

Le copilote est facultatif et se configure avec des **variables d'environnement** cote serveur — il n'y a pas d'ecran de saisie de cle dans l'application. Sans fournisseur configure, ses boutons restent absents.

| Variable | Defaut | Role |
|----------|--------|------|
| `AI_PROVIDER` | `anthropic` si `ANTHROPIC_API_KEY` est definie, sinon `openai` si `OPENAI_API_KEY` l'est, sinon `none` | `anthropic`, `openai`, `mistral`, `openai-compatible` ou `none` |
| `AI_API_KEY` | `ANTHROPIC_API_KEY`, sinon `OPENAI_API_KEY` | la cle du fournisseur |
| `AI_MODEL` | `claude-sonnet-5-5` (Anthropic), `mistral-large-latest` (Mistral), `gpt-4.1` (les autres) | le modele |
| `AI_BASE_URL` | l'adresse du fournisseur | obligatoire pour `openai-compatible` |
| `AI_HOURLY_QUOTA` | — (illimite) | messages du copilote par personne et par heure |
| `AI_PROVIDER_SSL_VERIFY` | `true` | `false` : le certificat du fournisseur n'est pas verifie — ses appels seulement |

Quelques exemples :

```env
# Anthropic
AI_PROVIDER=anthropic
AI_API_KEY=sk-ant-...

# Mistral
AI_PROVIDER=mistral
AI_API_KEY=...

# Azure OpenAI : le nom du deploiement comme modele
AI_PROVIDER=openai-compatible
AI_BASE_URL=https://votre-ressource.openai.azure.com/openai/v1
AI_API_KEY=...
AI_MODEL=votre-deploiement

# Un modele local servi par Ollama
AI_PROVIDER=openai-compatible
AI_BASE_URL=http://ollama:11434/v1
AI_API_KEY=ollama
AI_MODEL=llama3.2
```

`AI_BASE_URL` est ce qui precede `/chat/completions` (OpenAI, Mistral, `openai-compatible`). Pour `anthropic`, c'est l'adresse qui precede `/v1/messages` — `https://api.anthropic.com` par defaut.

:::note[Une cle est toujours necessaire]
Sans cle, le copilote reste desactive, y compris pour `openai-compatible` : donnez une valeur a `AI_API_KEY` meme si votre serveur n'en verifie pas.
:::

:::caution[Un certificat que le serveur ne reconnait pas]
Derriere un proxy d'entreprise qui re-signe le trafic, ou devant un serveur interne au certificat auto-signe, l'appel au fournisseur echoue sur une erreur de certificat. `AI_PROVIDER_SSL_VERIFY=false` leve la verification pour ces appels seulement : les connexions aux bases, l'OAuth et le SMTP gardent la leur. Le trafic reste chiffre, mais l'identite du serveur n'est plus prouvee — reservez-le a un reseau que vous maitrisez. Le serveur le rappelle au demarrage.
:::

Sans `AI_HOURLY_QUOTA`, le copilote n'a pas de limite. Avec, quand une personne atteint son quota horaire, le copilote le lui dit et l'invite a reessayer plus tard. Le quota est compte en memoire : il repart a zero au redemarrage du serveur.

Au demarrage, le serveur journalise le fournisseur et le modele retenus — ou la raison pour laquelle le copilote est desactive — et signale les anciennes variables (`OLLAMA_*`, `AZURE_OPENAI_*`, `MISTRAL_*`, `*_MODEL`) encore definies.

### Migrer depuis la v0.2.3

Les variables par fournisseur ont ete remplacees en v0.2.4 :

| Avant | Maintenant |
|-------|------------|
| `ANTHROPIC_API_KEY` + `ANTHROPIC_MODEL` | `AI_PROVIDER=anthropic`, `AI_API_KEY`, `AI_MODEL` (`ANTHROPIC_API_KEY` seule fonctionne toujours) |
| `OPENAI_API_KEY` + `OPENAI_MODEL` | `AI_PROVIDER=openai`, `AI_API_KEY`, `AI_MODEL` (`OPENAI_API_KEY` seule fonctionne toujours) |
| `MISTRAL_API_KEY` + `MISTRAL_MODEL` | `AI_PROVIDER=mistral`, `AI_API_KEY`, `AI_MODEL` |
| `AZURE_OPENAI_API_KEY`, `AZURE_OPENAI_ENDPOINT`, `AZURE_OPENAI_DEPLOYMENT` | `AI_PROVIDER=openai-compatible`, `AI_API_KEY`, `AI_BASE_URL=https://<ressource>.openai.azure.com/openai/v1`, `AI_MODEL=<deploiement>` |
| `OLLAMA_BASE_URL` + `OLLAMA_MODEL` | `AI_PROVIDER=openai-compatible`, `AI_BASE_URL=<ollama>/v1`, `AI_API_KEY=ollama`, `AI_MODEL` |

Les modeles par defaut ont aussi change : definissez `AI_MODEL` pour garder celui que vous utilisiez.

Voir [Variables d'environnement](/dblumi/fr/self-hosting/environment-variables/) pour la reference complete.