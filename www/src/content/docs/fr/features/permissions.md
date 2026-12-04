---
title: Droits
description: Groupes, droits d’administration, accès aux données par connexion, base, schéma ou table, masquage de colonnes et filtres de lignes.
---

Les droits s’accordent à des **groupes**, jamais à une personne à la fois, et ils **s’additionnent** : un utilisateur reçoit l’union de ce que lui donnent tous ses groupes. Ils se règlent dans **Administration › Permissions** (menu utilisateur, en haut à droite).

## Les groupes

Deux groupes existent toujours :

| Groupe | Rôle |
|---|---|
| **Administrateurs** | tous les droits, et un accès complet à toutes les connexions *partagées*. Rien à y régler. Le premier compte d’une nouvelle installation en fait partie |
| **Tous** | chaque utilisateur en fait partie, implicitement ; sa liste ne se modifie pas. Ce qu’on lui donne, tout le monde l’a |

Ils se renomment mais ne se suppriment pas. Les autres groupes se créent dans **Administration › Groupes** (voir [Groupes](/dblumi/fr/admin/groups/)) : accordez les accès larges à des groupes dédiés plutôt qu’à **Tous**.

Le **propriétaire** d’une connexion y a toujours un accès complet : il la modifie, la partage, la supprime et y accorde des droits, sans aucun droit particulier.

## Les droits d’administration

L’onglet **Droits d’administration** croise les groupes et les droits :

| Droit | Permet |
|---|---|
| **Créer des connexions** | ajouter ses propres connexions (et en dupliquer). **Tous** l’a par défaut |
| **Gérer les connexions** | modifier, supprimer et partager toutes les connexions visibles, et tenir les [dossiers partagés](/dblumi/fr/features/schema-erd/) |
| **Gérer les utilisateurs** | utilisateurs, groupes, membres et attributs — pas les membres d’**Administrateurs** |
| **Gérer les permissions** | accès aux données des groupes, et leurs droits d’administration |
| **Générer des données** | génération de données de test par l’IA |

Seul un administrateur donne ou retire **Gérer les utilisateurs** et **Gérer les permissions**. Les fonctions pour lesquelles un utilisateur n’a pas le droit lui sont masquées.

## L’accès aux données

L’onglet **Accès aux données** règle, pour un groupe, son accès à une **connexion** entière, puis l’affine par **base**, **schéma** ou **table** (dépliez la connexion).

| Accès | Permet |
|---|---|
| **Aucun** | rien : la connexion est invisible, la table absente de l’explorateur |
| **Restreint** | `SELECT`, sous les règles de colonnes et de lignes du groupe |
| **Lecture** | `SELECT` |
| **Écriture** | `SELECT`, `INSERT`, `UPDATE`, `DELETE`, `MERGE` |
| **Complet** | tout, structure comprise (`CREATE`, `ALTER`, `DROP`, `TRUNCATE`…) |

Comment l’accès effectif se calcule :

- **Dans un groupe**, le réglage le plus précis l’emporte : table, puis schéma, base, connexion. **Hérité** retire le réglage à ce niveau et reprend celui du dessus ; le sélecteur indique lequel.
- **Entre groupes**, le plus large l’emporte. Si un autre groupe de l’utilisateur lit la table en entier, les règles de colonnes et de lignes d’un groupe restreint ne s’appliquent pas.
- **Aucun** sur une connexion entière retire aussi les réglages plus fins et les règles du groupe sur celle-ci.

Partager une connexion avec un groupe (réglages de la connexion › **Groupes**) lui donne un accès **Complet**, à affiner ici. Retirer le groupe du partage supprime tous ses droits sur la connexion. Un partage direct avec un utilisateur lui donne toujours un accès complet.

## Les colonnes

Sur une table où l’accès du groupe est **Restreint**, dépliez la table pour régler chaque colonne :

| Colonne | Effet |
|---|---|
| **Visible** | la valeur telle quelle (par défaut) |
| **Masquée** | la colonne existe, mais sa valeur est remplacée par un **masque** : une expression SQL évaluée par la base, `'****'` par défaut. Elle peut citer d’autres colonnes de la ligne, par exemple `substr(email, 1, 2) \|\| '***'` (500 caractères au plus, sans `;`, `--` ni `/*`) |
| **Cachée** | la colonne n’existe plus pour le groupe : absente de l’explorateur et de `SELECT *`, refusée si on la nomme |

Quand plusieurs groupes d’un utilisateur sont restreints sur la même table, la règle de colonne la plus large l’emporte (visible, puis masquée, puis cachée).

## Les lignes

Une table restreinte peut aussi porter, pour un groupe, un **filtre de lignes** : des conditions sur ses colonnes, combinées par **toutes les conditions** (ET) ou **au moins une condition** (OU). Opérateurs : `=`, `≠`, parmi, hors de, `>`, `≥`, `<`, `≤`, contient (sans tenir compte de la casse), est vide, n’est pas vide.

Une valeur peut citer un **attribut de l’utilisateur qui lit** :

```text
region   =        {{user.region}}
canal    parmi    web, {{user.canaux}}
vendeur  =        {{user.email}}
```

- `{{user.id}}`, `{{user.email}}` et `{{user.name}}` existent toujours. Les autres attributs se saisissent par utilisateur dans **Administration › Utilisateurs** (modifier un utilisateur › **Attributs**).
- Pour parmi et hors de, tapez chaque valeur puis Entrée : une valeur peut contenir des virgules.
- Un attribut qui contient des virgules (`EU, US`) vaut plusieurs valeurs : utilisez-le avec `=` ou parmi.
- **Fermé par défaut :** une condition qui cite un attribut absent chez l’utilisateur, ou une colonne qui n’existe pas, est fausse — l’utilisateur ne voit aucune ligne.
- Avec plusieurs groupes restreints, une ligne est visible si *l’un* de leurs filtres l’accepte ; un groupe restreint sans filtre voit toutes les lignes.

## Ce que peut exécuter un utilisateur restreint

Pour qui n’est ni propriétaire, ni destinataire d’un partage direct, ni administrateur, ni en accès **Complet** sur toute la connexion, chaque instruction est analysée et comparée au niveau qu’elle demande (`SELECT` : lecture ; DML : écriture ; le reste : complet). Les tables sous règles de colonnes ou de lignes sont réécrites en sous-requête qui les applique. Sont refusés :

- plusieurs instructions à la fois, et le SQL qui ne peut pas être analysé ;
- les tables inconnues ou interdites, et les références à une autre base ;
- les écritures sur une table **Restreinte** — restreint n’autorise jamais l’écriture ;
- les fonctions hors d’une liste de fonctions scalaires et d’agrégat courantes, les fonctions de table et les appels de procédure ;
- les instructions autres que `SELECT`, le DML et le DDL connu (`SET`, `GRANT`, `COPY`…).

Les mêmes contrôles couvrent la grille de données, les exports et dumps (refusés sur les tables restreintes), `EXPLAIN`, l’éditeur de structure (accès complet), la comparaison, l’ERD, le constructeur de requêtes et le notebook, le copilot IA (il ne voit que le schéma filtré) et la génération de données (écriture sur la table). Les fonctions qui ne peuvent pas être contrôlées, comme l’écran des utilisateurs de la base, sont refusées aux utilisateurs restreints.

Les [tâches planifiées](/dblumi/fr/features/scheduled-tasks/) s’exécutent sur le serveur et sont réservées aux **administrateurs** ; une tâche est désactivée si son propriétaire ne l’est plus.

:::note[MongoDB et Redis]
Seul l’accès à la **connexion entière** s’applique : lecture autorise les commandes de lecture, écriture celles qui modifient les données, complet tout le reste. Les réglages par base, schéma ou table, l’accès **Restreint** et les règles de colonnes ou de lignes n’y sont pas disponibles.
:::

:::note[Collections d’API]
Une [collection d’API](/dblumi/fr/features/api-client/) se partage et se règle comme une connexion, sur la collection entière seulement : **Lecture** permet de la consulter et d’envoyer les requêtes GET, HEAD et OPTIONS, **Écriture** de modifier requêtes, dossiers et environnements et de tout envoyer.
:::

## Groupes de l’authentification unique

Avec [`OIDC_GROUPS_CLAIM`](/dblumi/fr/self-hosting/environment-variables/) (par exemple `groups`), chaque connexion SSO lit les groupes de l’utilisateur dans ce claim et les rapproche **par nom** des groupes dblumi existants (le `/` initial des chemins de groupes Keycloak est ignoré). Les groupes personnalisés de l’utilisateur sont remplacés par ceux trouvés ; aucun groupe n’est créé. Un groupe nommé `Administrateurs` fait de l’utilisateur un administrateur, et la synchronisation ne le retire jamais. Sans la variable, les appartenances ne changent pas. Voir [Auth & SSO](/dblumi/fr/self-hosting/auth-sso/).

## Mise à jour depuis les rôles

Avant la 0.3.0, chaque utilisateur avait un rôle (admin, éditeur ou lecteur). À la mise à jour :

- les admins rejoignent **Administrateurs** ;
- **Tous** reçoit **Créer des connexions**, que tous les rôles avaient ;
- s’il y avait des éditeurs, un groupe **Éditeurs** est créé avec **Générer des données**, et chaque éditeur le rejoint ;
- les lecteurs gardent leurs connexions, partages et requêtes enregistrées, au travers de **Tous** ;
- chaque connexion partagée avec un groupe devient un accès **Complet** de ce groupe sur la connexion.

## Limites

- Les administrateurs ne voient pas les connexions privées (non partagées) des autres, ni dans la liste ni dans les permissions.
- Les masques sont du SQL écrit par ceux qui accordent les droits, inséré tel quel.
- Les utilisateurs restreints sont limités à une liste fixe de fonctions courantes ; les fonctions propres à un moteur hors de cette liste sont refusées.
