---
title: Constructeur de requêtes
---

Construisez un SELECT sans l’écrire — tables, jointures, filtres, regroupements et tris — et regardez le SQL s’écrire au fur et à mesure, coloré, à droite.

## Ouvrir le constructeur

- Dans l’explorateur, clic droit sur une **table** (elle devient la table de départ), le dossier **Tables** d’un schéma, une **base**, ou une connexion sans bases, puis **Constructeur de requêtes…**.
- Dans la barre d’outils de l’éditeur SQL, **Constructeur** l’ouvre sur la connexion et la base de l’onglet courant.
- Sur la page Vue d’ensemble, **Constructeur de requêtes** au-dessus du diagramme ERD.

Le constructeur est disponible sur les connexions SQL (PostgreSQL, MySQL/MariaDB, SQLite, SQL Server, Oracle, Trino, Snowflake), pas sur MongoDB ni Redis.

## Deux modes

Le sélecteur de l’en-tête choisit comment construire la requête ; le constructeur retient votre choix.

- **Étapes** — la requête est une pile d’étapes à remplir de haut en bas, en langage courant : le plus guidé.
- **Visuel** — les tables sont dessinées sur un canevas et jointes en reliant leurs colonnes, avec les clauses dans des onglets en dessous.

Chaque mode garde sa propre requête. La première fois que vous passez en **Visuel**, le canevas reprend les étapes déjà choisies.

## Mode Étapes

- **Données** — choisissez la table de départ, puis **Joindre une table** : le type de jointure se choisit sur son schéma (**À gauche**, **Interne**, **À droite**, **Complète**, avec une phrase qui dit quelles lignes sont gardées), puis les colonnes qui correspondent. Les tables liées par une **clé étrangère** sont appariées pour vous ; **Autre condition** ajoute une paire de colonnes.
- **Filtrer** — ajoutez des filtres sur n’importe quelle colonne, combinés avec **toutes (AND)** ou **l’une (OR)**.
- **Résumer** — ajoutez des **mesures** (nombre de lignes, valeurs distinctes, somme, moyenne, minimum, maximum — chacune peut être nommée), **par** un ou plusieurs **regroupements**. **Filtrer le résumé** filtre ensuite sur les mesures (HAVING).
- **Colonnes** — par table, les colonnes à renvoyer (**Toutes**, **Aucune** ou une partie), et **Sans doublons (DISTINCT)**. Quand il y a un résumé, c’est lui qui fixe les colonnes du résultat.
- **Trier et limiter** — ajoutez des colonnes de tri (un clic inverse le sens) et une limite de lignes.

## Mode Visuel

### Tables et jointures

Le panneau de gauche liste les tables et vues de la base, avec une recherche. **Glissez** une table sur le canevas ou **cliquez** dessus. Chaque table affiche ses colonnes avec une case à cocher : cochez celles à renvoyer (ou **toutes les colonnes (\*)**).

- Quand une table arrive à côté d’une table à laquelle elle est liée par une **clé étrangère**, la jointure est ajoutée d’office.
- Pour joindre sur d’autres colonnes, **glissez d’une colonne vers une colonne** d’une autre table.
- L’étiquette d’un lien ouvre le menu du type de jointure : **INNER**, **LEFT**, **RIGHT** ou **FULL** (FULL n’est pas proposé sur MySQL, qui n’a pas de FULL OUTER JOIN) ; la croix supprime la jointure.
- Le champ de l’en-tête d’une table règle son **alias**. Ajouter deux fois la même table lui donne un alias automatique (`orders2`) — pratique pour les auto-jointures.

Les tables restées sans jointure sont ajoutées en `CROSS JOIN`.

### Colonnes

L’onglet **Colonnes** liste les colonnes choisies, dans l’ordre du SELECT (flèches pour réordonner) :

- **Alias** — nom `AS` de la colonne du résultat.
- **Agrégat** — COUNT, COUNT DISTINCT, SUM, AVG, MIN, MAX. **COUNT(\*)** ajoute un comptage de lignes.
- **Tri** — ASC ou DESC, et **Ordre** pour trier sur plusieurs colonnes (le plus petit d’abord).
- **Afficher** — décochez pour trier sur une colonne sans la renvoyer.

Dès qu’une colonne porte un agrégat, le **GROUP BY** est écrit automatiquement avec les autres colonnes affichées ou triées.

### WHERE et HAVING

L’onglet **WHERE** construit le filtre : une colonne, un opérateur (`=`, `<>`, `<`, `<=`, `>`, `>=`, `LIKE`, `NOT LIKE`, `IN`, `NOT IN`, `IS NULL`, `IS NOT NULL`, `BETWEEN`, `NOT BETWEEN`) et une valeur. Les conditions se combinent avec **Toutes (AND)** ou **L’une (OR)**, et **Groupe** imbrique un sous-groupe avec sa propre combinaison, par ex. `a = 1 AND (b = 2 OR c = 3)`.

Les valeurs sont écrites en littéraux pour vous : les nombres restent tels quels sur les colonnes numériques, le texte est mis entre quotes et échappé, `null` donne `NULL`. Pour `IN`, séparez les valeurs par des virgules (`a, b, 'c, d'`).

L’onglet **HAVING** fonctionne de la même façon sur les agrégats, pour filtrer les groupes (`COUNT(*) > 10`).

### Options

- **DISTINCT** supprime les lignes en double.
- **Limite** plafonne le nombre de lignes, dans la syntaxe de la base : `LIMIT n`, `SELECT TOP n` sur SQL Server, `FETCH FIRST n ROWS ONLY` sur Oracle.

## Exécuter la requête

L’aperçu SQL, coloré comme dans l’éditeur, suit chaque modification, avec les identifiants entre guillemets comme la base les attend. **Copier** le met dans le presse-papiers. Ensuite :

- **Ouvrir dans l’éditeur** ouvre la requête dans un nouvel onglet de l’éditeur, sur la même connexion et la même base, pour la terminer à la main ou l’enregistrer.
- **Exécuter** fait de même et la lance tout de suite.

La requête passe par le chemin d’exécution habituel : garde-fous et historique s’appliquent comme pour toute requête.
