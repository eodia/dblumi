---
title: Securite & Garde-fous
---

dblumi est construit avec la securite comme priorite.

## Garde-fous des requetes

Avant l'execution de toute requete destructrice, dblumi affiche une modale de confirmation avec le niveau de risque. Voir [Editeur SQL → Garde-fous de securite](/fr/features/sql-editor/#garde-fous-de-securite) pour le detail complet.

## Stockage des identifiants

- Les mots de passe des bases de donnees sont chiffres avec **AES-256-GCM**
- Les cles API des fournisseurs IA sont chiffrees avec **AES-256**
- Les variables secrètes du client API et les valeurs personnelles des variables sont chiffrées avec **AES-256-GCM**, jamais renvoyées au navigateur et masquées dans les réponses et l’historique
- Les identifiants ne quittent jamais votre serveur

## Authentification

- Email/mot de passe avec stockage hache securise (Argon2)
- OAuth/SSO : Keycloak (OIDC)
- Sessions basees sur JWT avec revocation de tokens

## Gestion des mots de passe

- **Changer le mot de passe** depuis le menu utilisateur (pour les comptes locaux, pas OAuth)
- **Mot de passe oublie** avec lien de reinitialisation par email (necessite la configuration SMTP)
- Indicateur de force du mot de passe (faible / correct / fort)
- Les tokens de reinitialisation sont haches (SHA-256) et a usage unique, expirent apres 1 heure
- Toutes les sessions existantes sont invalidees apres un changement ou une reinitialisation

## Droits

Les utilisateurs n’ont pas de rôle : des **groupes** portent les droits d’administration (créer ou gérer des connexions, gérer les utilisateurs ou les permissions, générer des données) et l’accès aux données par connexion, base, schéma ou table — aucun, restreint, lecture, écriture ou complet —, avec masquage de colonnes et filtres de lignes en accès restreint. Le SQL d’un utilisateur restreint est analysé et contrôlé avant de s’exécuter, et refusé s’il ne peut pas l’être. Voir [Droits](/dblumi/fr/features/permissions/).

## Controle d'acces par connexion

Chaque connexion peut être privée, partagée avec des utilisateurs précis (accès complet) ou avec des groupes (accès complet, à affiner dans **Administration › Permissions**). Les administrateurs voient toutes les connexions partagées, pas les connexions privées des autres.