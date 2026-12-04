---
title: Groupes
---

Les groupes portent les [droits](/dblumi/fr/features/permissions/) : droits d’administration et accès aux données s’accordent à des groupes, jamais à un utilisateur à la fois, et s’additionnent d’un groupe à l’autre.

## Les groupes système

- **Administrateurs** — tous les droits et un accès complet aux connexions partagées. Seul un administrateur en change les membres.
- **Tous** — chaque utilisateur en fait partie ; ses membres ne se modifient pas.

Ils se renomment mais ne se suppriment pas.

## Créer un groupe

Les utilisateurs qui ont le droit **Gérer les utilisateurs** vont dans **Administration › Groupes** et cliquent sur **Nouveau groupe** : un nom, une description facultative, une couleur. Donnez-lui ensuite des droits et des accès aux données dans **Administration › Permissions**.

## Les membres

Cliquez sur le nombre de membres d’un groupe pour ajouter des utilisateurs par nom ou e-mail, ou en retirer. Les groupes d’un utilisateur se règlent aussi depuis **Administration › Utilisateurs**, ou viennent de votre fournisseur d’identité avec [`OIDC_GROUPS_CLAIM`](/dblumi/fr/self-hosting/auth-sso/).

## Partager avec un groupe

En partageant une connexion, choisissez des groupes sous **Groupes** : chacun reçoit un accès **Complet** à la connexion, à affiner dans **Administration › Permissions**. Retirer un groupe du partage supprime tous ses droits sur la connexion. Les requêtes enregistrées se partagent aussi avec des groupes.

Supprimer un groupe retire ses appartenances, ses droits et ses permissions sur les données.