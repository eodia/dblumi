---
title: Gestion des utilisateurs
---

Les utilisateurs qui ont le droit **Gérer les utilisateurs** (les administrateurs l’ont) gèrent tout le monde depuis **Administration › Utilisateurs** (menu utilisateur, en haut à droite).

## Actions

- **Voir** tous les utilisateurs inscrits, avec un badge **Administrateur** et leurs groupes
- **Modifier** le nom, l’e-mail, les [groupes](/dblumi/fr/admin/groups/) et les **attributs** d’un utilisateur
- **Supprimer** un utilisateur et révoquer ses sessions

Les utilisateurs n’ont plus de rôle : ce qu’ils peuvent faire vient de leurs groupes. Voir [Droits](/dblumi/fr/features/permissions/).

## Les administrateurs

Un utilisateur est administrateur quand il fait partie du groupe **Administrateurs** : ajoutez-le depuis les groupes de l’utilisateur ou depuis les membres du groupe. Seul un administrateur peut en nommer ou en retirer un, et seul un administrateur peut en supprimer un. Le premier compte d’une nouvelle installation est administrateur.

## Les attributs

Les attributs sont des paires clé / valeur libres (`region` = `EU`) que les [filtres de lignes](/dblumi/fr/features/permissions/#les-lignes) lisent sous la forme `{{user.region}}`. Une clé commence par une lettre ou `_`, ne contient que des lettres, chiffres et `_`, et ne peut pas être `id`, `email` ni `name`, qui existent toujours. Une valeur avec des virgules vaut plusieurs valeurs.

## Inviter des utilisateurs

Pour l’instant, les utilisateurs s’inscrivent eux-mêmes ou se connectent par [SSO](/dblumi/fr/self-hosting/auth-sso/). Un nouvel utilisateur ne fait partie que de **Tous** tant que vous ne l’ajoutez pas à des groupes — ou que le SSO ne le fait pas avec `OIDC_GROUPS_CLAIM`.