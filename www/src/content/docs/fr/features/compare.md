---
title: Comparaison de schémas et de données
---

Comparez deux bases et générez le script SQL qui rend la **cible** identique à la **source**, comme la *Synchronisation de structure* et la *Synchronisation de données* de Navicat.

Ouvrez-la depuis l'explorateur (clic droit sur une connexion ou une base › **Comparer les schémas…** / **Comparer les données…**) ou depuis la palette de commandes (**Comparer les schémas et les données**).

## Choisir les deux côtés

Chaque côté est une connexion, une base (sur les serveurs qui en ont plusieurs) et, sur PostgreSQL, SQL Server et Oracle, un schéma (celui par défaut s'il est laissé vide). Les deux côtés peuvent être sur la même connexion ou sur deux connexions différentes, mais doivent utiliser le même moteur : PostgreSQL ↔ PostgreSQL, MySQL/MariaDB ↔ MySQL/MariaDB, SQL Server ↔ SQL Server, SQLite ↔ SQLite, Oracle ↔ Oracle. Seules les connexions auxquelles vous avez accès sont proposées. Le bouton ⇄ inverse source et cible.

## Comparaison de schémas

La comparaison liste les tables, les vues et, sur PostgreSQL, les types énumérés et les séquences, avec un statut :

| Statut | Signification |
|---|---|
| **ajouté** | uniquement dans la source — sera créé sur la cible |
| **supprimé** | uniquement dans la cible |
| **modifié** | présent des deux côtés avec des différences |
| **identique** | aucune différence |

Sélectionnez un objet pour voir côte à côte ses colonnes, sa clé primaire, ses index, ses contraintes d'unicité et CHECK, ses clés étrangères et son commentaire (les changements de type, de nullabilité, de défaut, d'auto-incrément, de colonne générée, de commentaire et de collation sont signalés), ou les deux définitions d'une vue.

Chaque objet modifié a une case à cocher : seuls les objets cochés vont dans le script (**Tout sélectionner** / **Tout désélectionner** ; l'en-tête compte les objets inclus et les instructions). À côté, le nombre d'instructions que l'objet produit et un badge de risque — le plus élevé de ses instructions :

| Risque | Quand |
|---|---|
| **danger** | perte de données : `DROP TABLE` / `DROP COLUMN`, type réduit (`varchar(255)` → `varchar(50)`, précision numérique réduite, `bigint` → `int`), reconstruction d'une table SQLite, colonne qui devient ou cesse d'être générée (supprimée puis recréée) |
| **attention** | peut échouer sur les données existantes : `SET NOT NULL`, nouvelle colonne `NOT NULL` sans défaut, nouvelle clé primaire, contrainte d'unicité, CHECK ou clé étrangère sur une table remplie, changement de type qui demande une conversion (PostgreSQL reçoit `USING col::type`), suppression d'un type ou d'une séquence encore utilisés |
| **info** | verrous ou opérations longues : création d'index (sur PostgreSQL, envisagez `CREATE INDEX CONCURRENTLY`, non appliqué car impossible dans une transaction), nouvelle valeur d'enum |

Ce qui est comparé : les colonnes (type, nullabilité, défaut, identité / auto-incrément / serial, colonnes générées, commentaires ; `ON UPDATE` et collation sur MySQL), les clés primaires, contraintes d'unicité et index, les contraintes CHECK, les clés étrangères, les commentaires de table, les vues ; sur PostgreSQL aussi les types énumérés (`CREATE TYPE` / `ALTER TYPE … ADD VALUE`) et les séquences qui n'appartiennent pas à une colonne.

L'onglet **Script** affiche le script de migration, dans un ordre sûr : les vues qui dépendent d'une table ou d'une vue modifiée (PostgreSQL, SQLite) et les clés étrangères, index et contraintes des colonnes modifiées sont supprimés d'abord, les tables supprimées le sont enfants d'abord ; viennent ensuite types et séquences, nouvelles tables, colonnes ajoutées et modifiées, clés primaires, index, CHECK et clés étrangères ; les vues sont recréées à la fin (celles dont d'autres dépendent d'abord), puis les types et séquences inutilisés sont supprimés. Les noms sont échappés selon le dialecte et qualifiés par le schéma cible ; dans les définitions de vues, les références au schéma source sont réécrites vers le schéma cible. **Copier** le place dans le presse-papiers, **Ouvrir dans l'éditeur** l'ouvre dans un nouvel onglet sur la cible, où s'appliquent les garde-fous habituels de l'éditeur, et **Exécuter sur la cible…** lance la migration depuis dblumi (voir [Exécuter la migration](#exécuter-la-migration)).

Options :

- **Inclure les suppressions** — désactivée par défaut : les `DROP TABLE` / `DROP COLUMN` (et les vues supprimées) sont écrits en commentaire, rien n'est perdu par erreur. Activez-la pour en faire de vraies instructions.
- **Inclure les vues** — compare aussi les définitions des vues.

La génération de script couvre PostgreSQL, MySQL/MariaDB, SQL Server, SQLite et Oracle (au mieux). SQLite ne sait pas modifier une colonne : la table est reconstruite (nouvelle table, copie des colonnes communes, échange).

## Comparaison de données

Choisissez les tables à comparer parmi celles que les deux côtés ont en commun, puis **Comparer**. Les lignes sont appariées par **clé primaire** — une table sans clé, ou avec une clé différente de chaque côté, est refusée. Les lignes sont lues par lots triés sur la clé, jusqu'à une limite par table (100 000 lignes par défaut, réglable jusqu'à 1 000 000).

Pour chaque table : le nombre de lignes identiques, de lignes différentes, de lignes uniquement dans la source et uniquement dans la cible, les colonnes qui diffèrent et un échantillon des différences. Le script est un ensemble de `DELETE` (lignes uniquement dans la cible), d'`INSERT` (lignes uniquement dans la source) et d'`UPDATE` (lignes différentes) pour la cible, avec des littéraux échappés selon son dialecte. Les suppressions passent d'abord, tables enfants avant leurs parents, puis les insertions, parents avant enfants (clés étrangères entre les tables comparées). Les insertions sont regroupées en `INSERT` multi-lignes (jusqu'à 500 lignes ; une ligne par instruction sur Oracle) et les suppressions en lots `WHERE clé IN (…)`. Les valeurs d'identité sont conservées (`OVERRIDING SYSTEM VALUE` sur PostgreSQL, `SET IDENTITY_INSERT` sur SQL Server) et les séquences repositionnées après les valeurs insérées. Les suppressions portent un risque **danger** (qui cite les tables en cascade). Les colonnes présentes d'un seul côté, et les colonnes générées, sont ignorées.

Chaque table avec des différences a une case à cocher pour garder ou écarter ses instructions, le nombre d'instructions et son badge de risque.

Quand la limite est atteinte, la comparaison est partielle : le script ne contient alors que des `UPDATE`, car une ligne manquante ne se distingue pas d'une ligne au-delà de la limite.

## Exécuter la migration

L'onglet **Script** liste les instructions du script dans leur ordre d'exécution, chacune avec son type (création de table, ajout de colonne, `UPDATE`…), l'objet visé et, le cas échéant, un badge de risque (**info**, **attention**, **danger** — par exemple une suppression de colonne ou un changement de type qui peut tronquer des données ; survolez-le pour lire le détail). Décochez les instructions à écarter ; celles générées en commentaire (les suppressions sans l'option « Inclure les suppressions ») sont grisées et ne sont jamais exécutées. La vue **Texte complet** affiche toujours le script entier. **Copier**, **Exporter .sql** et **Ouvrir dans l'éditeur** portent sur les instructions cochées.

**Exécuter sur la cible…** ouvre la fenêtre de migration :

- un résumé : la connexion cible, sa base, son schéma et son environnement, le nombre d'instructions par type, et la liste des risques. S'il y a au moins un risque « danger », il faut cocher une case de confirmation pour continuer ;
- le **mode** :
  - **Une seule transaction** (PostgreSQL, SQLite, SQL Server, dont les changements de structure sont transactionnels) : tout ou rien, la migration est annulée à la première erreur ;
  - **Séquentiel** : les instructions sont exécutées et validées une à une, avec arrêt à la première erreur ; ce qui précède reste appliqué. C'est le seul mode sur MySQL/MariaDB et Oracle, qui valident chaque `CREATE` / `ALTER` / `DROP` aussitôt ;
- **Tester (rollback)** (PostgreSQL, SQLite, SQL Server) exécute toute la migration dans une transaction puis l'annule toujours : vous savez si elle passe sans rien changer ;
- sur une connexion marquée **prod**, il faut saisir le nom de la base (ou de la connexion) pour confirmer.

Le résultat affiche chaque instruction avec sa durée et le nombre de lignes touchées ; celle qui a échoué est mise en évidence avec le message de la base, et les suivantes sont marquées « non exécutée ». **Recomparer** relance ensuite la comparaison pour vérifier que la cible correspond désormais à la source.

La migration s'exécute avec vos droits sur la cible, comme une requête d'écriture dans l'éditeur : elle est refusée sur une connexion en lecture seule, et les [permissions](/dblumi/fr/features/permissions/) par table s'appliquent. Chaque exécution (test compris) est enregistrée dans votre historique des requêtes. Limites : 5 000 instructions par exécution, 15 minutes par instruction. Pensez à sauvegarder la cible avant une migration importante (par exemple avec une [tâche planifiée](/dblumi/fr/features/scheduled-tasks/) de sauvegarde).

## Limites

- L'introspection Oracle est faite au mieux (identité, colonnes virtuelles, CHECK et commentaires lus quand les vues du catalogue existent).
- Non comparés : triggers, fonctions et procédures, domaines PostgreSQL, contraintes d'exclusion, partitions, droits, collations (sauf celle d'une colonne MySQL), commentaires sur SQL Server et SQLite.
- Retirer ou réordonner les valeurs d'un type énuméré PostgreSQL ne peut pas être généré : le script le signale, recréez le type à la main. Avant PostgreSQL 12, `ALTER TYPE … ADD VALUE` ne peut pas s'exécuter dans une transaction.
- La reconstruction d'une table SQLite ne recrée pas ses triggers.
- `CREATE INDEX CONCURRENTLY` est seulement suggéré, jamais généré.
- Les définitions de vues sont copiées telles que la base les restitue ; seules les références qualifiées au schéma source sont réécrites.
- L'insertion de lignes peut échouer si la cible a des colonnes `NOT NULL` absentes de la source.
- Relisez le script avant de l'exécuter, surtout les changements de type sur des tables remplies.
