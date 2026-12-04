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

Le copilote s’ouvre par **Demander au copilot**, en haut à droite de la barre de titre, ou avec <kbd>Ctrl</kbd>+<kbd>J</kbd> (<kbd>⌘</kbd>+<kbd>J</kbd> sur macOS) depuis n’importe quelle page.

## Ce que le copilote peut faire

- **Generer du SQL** a partir d'une description en langage naturel
- **Expliquer** une requete en termes simples
- **Optimiser** une requete lente
- **Repondre aux questions** sur votre schema
- **Associer les colonnes** lors de l'import d'un fichier dans une table existante

![Le Copilot IA genere une requete SQL a partir d'une description en langage naturel](/dblumi/images/feature-ai.png)

## Corriger une erreur

Quand une requête échoue, le panneau des résultats propose **Corriger** à côté de **Expliquer avec Copilot**. Le serveur envoie au modèle l’instruction en échec, le message d’erreur, le dialecte de la base et la structure des tables que nomme l’instruction (colonnes, types, index, clés étrangères — les autres tables par leur nom seulement), et lui demande l’instruction corrigée avec une explication d’une phrase. Aucune ligne de données n’est envoyée.

La correction s’ouvre sous forme de différence (en rouge ce qui a été exécuté, en vert la correction) :

- **Appliquer** remplace dans l’éditeur l’instruction exécutée — la sélection ou l’instruction si vous n’avez exécuté qu’une partie du texte, sinon tout le texte. `Ctrl+Z` l’annule.
- **Appliquer et exécuter** exécute en plus l’instruction corrigée.
- **Annuler** laisse l’éditeur tel quel.

## Expliquer une requête

**Expliquer** dans la barre d’outils de l’éditeur, **Expliquer avec Copilot** dans le menu du clic droit de l’éditeur, ou `Ctrl+Maj+E` (`⇧⌘E` sur macOS) : le copilote explique la sélection, ou l’instruction sous le curseur quand rien n’est sélectionné. L’explication s’affiche au fil de l’eau dans un panneau latéral, dans la langue de l’interface : ce que fait la requête en bref, étape par étape, puis les points d’attention (performances, gestion des `NULL`, index qui aideraient). Comme pour une correction, seuls le SQL et la structure du schéma sont envoyés.

Corriger et expliquer demandent un fournisseur d’IA (les boutons sont masqués sinon), respectent les droits d’accès à la connexion et comptent dans le même quota horaire que le copilote.

## Connaissance du contexte

Le copilote connait votre requete actuelle, la table active et le schema de votre base de donnees — ses suggestions sont donc pertinentes pour votre modele de donnees reel.

## Pieces jointes

Joignez des fichiers a votre message avec le trombone, en les glissant sur le champ, ou en collant une capture d'ecran : PDF, classeur Excel (`.xlsx`), document Word ou PowerPoint, texte, CSV, JSON, SQL… et images. Le serveur en lit le texte (un CSV par feuille pour un classeur) ; une image est donnee telle quelle au modele, qui doit savoir lire les images.

Cinq fichiers au plus par message, 10 Mo chacun (5 Mo pour une image), 20 Mo en tout. Le texte lu dans un fichier est enregistre avec la conversation (20 000 caracteres au plus par fichier, 60 000 par message) : le modele le relit aux tours suivants. Une image n'est pas enregistree, seul son nom l'est.

## Historique des conversations

Les conversations sont enregistrees sur le serveur, pour vous seul. L'en-tete du copilote propose :

- **Nouvelle conversation** (icone crayon) : vide le panneau ; votre prochain message ouvre une nouvelle conversation enregistree.
- **Historique** (icone horloge) : vos conversations passees, les plus recentes d'abord, groupees par jour (aujourd'hui, hier, 7 et 30 derniers jours, plus ancien), avec leur connexion et leur base. Cherchez dans leurs titres et leurs messages, cliquez sur l'une pour la rouvrir — sur sa connexion si elle vous est encore accessible — et poursuivez : le modele relit la conversation enregistree, pas ce que garde le navigateur. Renommez-la avec le crayon (ou un double-clic), supprimez-la avec la corbeille, ou supprimez-les toutes.

Une conversation prend pour titre sa premiere question. La conversation ouverte reste la meme quand vous fermez puis rouvrez le panneau, et apres un rechargement de la page. Les reponses en erreur sont gardees avec leur erreur mais ne sont pas renvoyees au modele. Supprimer une connexion garde ses conversations.

## A la voix

Dans Chrome et Edge, le micro du champ dicte la question : elle part des que vous cessez de parler, et la reponse est lue a voix haute. La dictee passe par la reconnaissance vocale du navigateur (Chrome et Edge envoient le son au service de leur editeur) ; Firefox n'en a pas, le micro n'y est pas propose.

Le bouton Arreter interrompt une reponse en cours.

## Generateur de donnees de test

Clic droit sur une table dans l'explorateur › **Generer des donnees de test…** : choisissez un nombre de lignes (jusqu'a 1 000) et, quand une IA est configuree, decrivez ce que vous voulez en langage courant (*clients francais, e-mails realistes, dates en 2024*). Le serveur envoie au modele les colonnes de la table, leurs types, les cles primaires et uniques, les cles etrangeres avec des valeurs existantes des colonnes referencees, et quelques lignes existantes (textes raccourcis) ; il demande les lignes en JSON, par lots de 25.

Les lignes sont verifiees avant de vous etre montrees : valeurs converties dans le type des colonnes (nombres, booleens, dates `AAAA-MM-JJ` / `AAAA-MM-JJ HH:MM:SS`), cles etrangeres remplacees par des valeurs existantes quand le modele en invente, valeurs de cles uniques ou primaires deja prises regenerees, colonnes auto-incrementees / identity laissees a la base. Les lignes que le modele ne fournit pas sont completees par des valeurs aleatoires, et la fenetre l'indique.

L'apercu montre les 200 premieres lignes. **Inserer** les ajoute dans une transaction (tout ou rien ; il faut le droit **Générer des données** et l’écriture sur la table), **Ouvrir le script** place les `INSERT` dans un nouvel onglet de l'editeur. Sans IA (`AI_PROVIDER=none`), la meme fenetre genere des valeurs aleatoires d'apres le nom et le type des colonnes. MongoDB et Redis ne sont pas pris en charge.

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