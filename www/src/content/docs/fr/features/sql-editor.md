---
title: Editeur SQL
---

L'editeur SQL est le coeur de dblumi. Il supporte PostgreSQL, MySQL, SQL Server, Oracle, SQLite, Trino et Snowflake avec coloration syntaxique, auto-complétion et streaming des résultats en temps réel — et parle mongosh sur MongoDB et redis-cli sur Redis.

![Editeur SQL avec coloration syntaxique et resultats](/dblumi/images/feature-editor.png)

## Fonctionnalites cles

- **Coloration syntaxique** pour PostgreSQL, MySQL, SQL Server (T-SQL), Oracle, SQLite, Trino et Snowflake (la grammaire PostgreSQL est utilisée pour SQLite, Trino et Snowflake), les commandes mongosh et les commandes redis-cli
- **Auto-completion** pour les noms de tables, colonnes et mots-cles SQL
- **Rechercher et remplacer** — `Ctrl+F` recherche, `Ctrl+R` (ou `Ctrl+H`) remplace aussi : respect de la casse (`Alt+C`), mot entier (`Alt+W`), expression régulière (`Alt+R`), nombre de résultats, `Entrée` / `Maj+Entrée` pour le suivant ou le précédent, `Ctrl+Alt+Entrée` pour tout remplacer. Le même composant est dans les éditeurs du client d’API
- **Curseurs multiples** — `Ctrl+D` ajoute l’occurrence suivante, `Ctrl+Maj+L` toutes, `Alt`+glisser sélectionne une colonne
- **Execution partielle** — selectionnez une partie de la requete et executez uniquement celle-ci
- **Expliquer et corriger avec l’IA** — `Ctrl+Maj+E` explique la sélection ou l’instruction sous le curseur ; une requête en échec propose **Corriger** (voir [Copilot IA](/dblumi/fr/features/ai-copilot/#corriger-une-erreur))
- **Streaming des resultats** — les lignes apparaissent au fur et a mesure, sans attendre le jeu de resultats complet
- **Historique des requetes** — chaque requête exécutée est enregistrée sur le serveur et se retrouve depuis n'importe quel navigateur (voir [Historique des requêtes](#historique-des-requêtes))
- **Export des resultats** — telechargement en CSV, JSON ou SQL

## Historique des requêtes

Chaque instruction exécutée depuis l'éditeur — seule ou dans un script — est enregistrée sur le serveur avec sa connexion et sa base, son statut (réussie, en erreur, ou annulée si vous êtes parti avant la fin), sa durée et son nombre de lignes. Les pages suivantes, les tris de la grille et l'ouverture d'une table ne sont pas réenregistrés.

Ouvrez le panneau **Historique** avec l'icône horloge de la barre d'onglets de l'éditeur, ou depuis la palette de commandes (`Ctrl+K`). Vous pouvez y :

- chercher dans le texte SQL, et filtrer par connexion (la connexion courante par défaut) et par statut ;
- ouvrir une requête dans un nouvel onglet sur sa connexion, l'insérer dans l'éditeur courant, ou la copier ;
- supprimer une entrée, ou vider l'historique (de la connexion choisie, ou en entier).

La Vue d'ensemble montre les dernières requêtes de la connexion courante dans son onglet **Récentes**.

L'historique est personnel : personne d'autre, administrateurs compris, ne peut le lire depuis l'application. Seul le texte SQL est conservé, jamais les résultats. Une connexion supprimée garde son historique sous son dernier nom. Chaque utilisateur garde par défaut ses 5 000 entrées les plus récentes ; l'administrateur règle ce nombre avec [`QUERY_HISTORY_LIMIT`](/dblumi/fr/self-hosting/environment-variables/) (`0` coupe l'enregistrement).

L'historique que les versions précédentes gardaient dans le navigateur est transféré sur le serveur à la première ouverture de dblumi.

## Garde-fous de securite

dblumi detecte les requetes potentiellement destructrices et vous avertit avant l'execution :

| Niveau | Couleur | Exemples |
|--------|---------|----------|
| 1 | Bleu | INSERT, UPDATE, DELETE |
| 2 | Jaune | Mises a jour massives sans WHERE |
| 3 | Orange | DROP, TRUNCATE |
| 4 | Rouge | DROP DATABASE, DROP SCHEMA |

Vous devez confirmer explicitement avant qu'une requete signalee ne s'execute.

## Plan d'exécution

**Expliquer** (à côté d'**Exécuter**, et dans la barre des résultats) montre comment la base va exécuter la sélection — ou la première instruction de l'éditeur — sous forme d'arbre plutôt que de texte `EXPLAIN` brut. Disponible pour PostgreSQL, MySQL / MariaDB, SQLite, SQL Server et Oracle ; Trino, Snowflake et MongoDB gardent la bascule `EXPLAIN` en texte.

| Base | Lecture du plan |
|------|-----------------|
| PostgreSQL | `EXPLAIN (FORMAT JSON)` |
| MySQL / MariaDB | `EXPLAIN FORMAT=JSON` |
| SQLite | `EXPLAIN QUERY PLAN` (pas de coûts : opérations et index seulement) |
| SQL Server | `SET SHOWPLAN_XML ON` — l'instruction est compilée, pas exécutée |
| Oracle | `EXPLAIN PLAN FOR` puis `PLAN_TABLE` |

Chaque nœud affiche son opération, la table et l'index utilisés, les lignes estimées, son coût et une barre avec sa part du plan entier (le coût du nœud seul, sans ses enfants). Les nœuds les plus coûteux sont mis en évidence, et des avertissements signalent :

- les parcours complets de grosses tables,
- les estimations éloignées de plus de 10× du nombre réel de lignes,
- les tris ou hachages qui débordent sur disque,
- les boucles imbriquées exécutées des milliers de fois,
- les jointures sans prédicat et les statistiques manquantes (SQL Server).

Cliquez ou survolez un nœud pour voir toutes ses propriétés ; **Brut** affiche le JSON, le texte ou le XML d'origine, prêt à copier. Les flèches du clavier parcourent l'arbre et déplient ou replient les nœuds ; le bouton de fermeture ramène les résultats.

### Expliquer avec ANALYZE

Sur PostgreSQL et MySQL 8.0.18+, **Expliquer avec ANALYZE** (la flèche à côté d'**Expliquer**) exécute l'instruction pour mesurer les temps, lignes et boucles réels. Les barres montrent alors la part de chaque nœud dans le temps mesuré. Après confirmation, l'instruction tourne dans une transaction annulée : les écritures sont défaites, sauf le DDL MySQL, les tables non transactionnelles (MyISAM…), les séquences et les effets externes.
