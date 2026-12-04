---
title: Schema & ERD
---

Parcourez le schema de votre base de donnees et visualisez les relations entre tables.

![Vue d'ensemble avec explorateur de schema et diagramme ERD](/dblumi/images/feature-schema.png)

## Explorateur de schema

La barre latérale est un explorateur : connexions › bases › schémas › tables, vues, vues matérialisées, fonctions et requêtes enregistrées de la base. Un clic ouvre une table ; un clic du milieu l’ouvre dans un nouvel onglet. Chaque nœud a son menu contextuel.

Sur un serveur, le menu contextuel crée une base et en **supprime** une (PostgreSQL, MySQL/MariaDB, SQL Server ; propriétaire, administrateur ou droit **Gérer les connexions** seulement, jamais la base de la connexion — les sessions ouvertes dessus sont coupées avant). Sur PostgreSQL et SQL Server, **Modifier…** sur une base la **renomme** aussi, aux mêmes conditions : les onglets ouverts dessus et ses requêtes enregistrées suivent le nouveau nom (MySQL/MariaDB n’a pas de renommage). Les nouvelles requêtes s’ouvrent sur une base, pas sur le serveur. **Dupliquer** copie une connexion que vous gérez, mot de passe compris, en connexion privée dans le même dossier.

### Recherche

Le champ de recherche au-dessus de l’explorateur fouille toutes les connexions, bases et collections d’API, pas seulement celles qui sont ouvertes : une table, une vue ou une fonction, une **colonne**, une base, une requête enregistrée, une requête HTTP (nom ou URL) ou un dossier d’API. Les connexions, bases et dossiers qui contiennent un résultat se déplient d’eux-mêmes ; les schémas se chargent en arrière-plan (un indicateur tourne pendant ce temps). **Entrée** reporte la recherche dans la palette de commandes.

### Palette de commandes

`Ctrl+K` (`⌘K` sur macOS) ouvre la palette depuis n’importe où, même depuis un éditeur. Elle cherche les tables, vues, fonctions, bases, connexions, requêtes enregistrées, collections et requêtes d’API, onglets ouverts et commandes, en tolérant les accents, les fautes de frappe et les abréviations (`accus` trouve `account_users`), et classe en tête ce que vous ouvrez souvent. Champ vide, elle liste vos éléments récents et les onglets ouverts.

- Commencez par `#` pour les bases et les tables seulement, `@` pour l’API, `>` pour les commandes. **Retour arrière** dans le champ vide (ou **Échap**) revient à tout.
- **Tab** sur une connexion, une base, une table ou une collection cherche dedans ; sur une table, cela liste ses colonnes.
- Le volet de droite prévisualise la sélection : les colonnes d’une table, le SQL d’une requête, l’URL d’une requête HTTP.
- **Entrée** ouvre l’élément et le montre dans l’explorateur.

### Dossiers de connexions

Rangez vos connexions dans des dossiers, imbriqués à volonté : **Nouveau dossier** à côté de la recherche, puis glissez une connexion ou un dossier sur un autre (ou sur l’espace vide pour le remonter à la racine), ou passez par **Déplacer vers** dans son menu contextuel. Chaque dossier a une couleur et un picto — un pictogramme, un emoji ou une image. Les dossiers sont personnels : chacun range à sa façon les connexions partagées. Ceux qui gèrent les connexions (administrateurs, détenteurs de **Gérer les connexions**) peuvent aussi cocher **Dossier partagé** en créant un dossier à la racine : tout le monde le voit, marqué d’une icône de personnes, et une connexion qui y est rangée l’est pour tous — sauf pour qui la range dans un dossier à lui. Eux seuls le modifient, y rangent des connexions ou les en sortent ; un dossier partagé n’apparaît aux autres que s’il contient une connexion qu’ils voient, et ses sous-dossiers sont partagés aussi.

Une connexion reçoit aussi une couleur et un picto, choisis à côté de son nom dans le formulaire de connexion ; ils s’affichent dans l’explorateur et sur ses onglets. Panneau latéral replié, sa colonne d’icônes liste vos connexions : survolez pour le nom, cliquez pour rouvrir le panneau sur cette connexion.

Les bases et les tables aussi : **Modifier…** dans le menu contextuel d’une base (un seul dialogue pour son nom, quand on peut la renommer, et son apparence ; enregistrés ensemble), **Couleur et picto…** dans celui d’une table. Ils sont partagés par toutes les personnes qui utilisent la connexion, et seules celles qui la gèrent (son créateur, un administrateur, un détenteur de **Gérer les connexions**) peuvent les choisir ; **Par défaut** rend l’apparence habituelle.

### Synchroniser par glisser-déposer

Glissez une table sur une autre base (ou une connexion sans bases) : l’assistant de synchronisation s’ouvre sur cette table, d’une base vers l’autre, structure et données.

## Explorateur de table

Cliquez sur **Parcourir** sur une table pour voir ses lignes, modifier des valeurs, inserer de nouvelles lignes ou supprimer des enregistrements (avec confirmation par glissement de securite).

### Filtres

**Filtrer** ouvre la barre de filtres : une ligne par condition (colonne, opérateur — `=`, `!=`, `<`, `>`, `<=`, `>=`, `LIKE`, `NOT LIKE`, `ILIKE`, `IN`, `NOT IN` avec des valeurs séparées par des virgules, `IS NULL`, `IS NOT NULL` — et valeur), toutes combinées par AND. **Ctrl+Entrée** les applique.

- **Texte brut** affiche les filtres sous la forme de la clause `WHERE` que dblumi exécute (sans le mot-clé, identifiants et valeurs entre guillemets selon la base), ou du filtre `find()` sur MongoDB, pour les copier ou les coller. Modifiez-la puis appliquez : une clause faite de conditions simples reliées par AND redevient des lignes de filtre ; le reste (`OR`, fonctions, sous-requêtes…) est appliqué tel quel, comme une seule condition qui passe par les [garde-fous](/fr/features/sql-editor/#garde-fous-de-securite) — plusieurs instructions ou des commentaires sont refusés.
- **Historique** liste les filtres appliqués sur cette table (par connexion et par base, du plus récent au plus ancien, 50 au plus), avec un champ de recherche : cliquez sur un filtre pour l’appliquer de nouveau, retirez-en un ou effacez l’historique. Les cinq derniers apparaissent aussi en suggestions quand la barre de filtres est vide. L’historique est conservé dans le navigateur.

## Editeur de structure

Créez ou modifiez une table directement depuis dblumi sur PostgreSQL, MySQL/MariaDB, SQL Server, Oracle et SQLite. L’éditeur charge la structure réelle de la table depuis le catalogue de la base et comporte cinq onglets :

- **Colonnes** : ajoutez, renommez, retypez ou supprimez des colonnes, et réglez la nullabilité, la valeur par défaut, l’identité/auto-incrément, la clé primaire et le commentaire. La liste des types correspond à la base. Sur SQL Server, les renommages passent par `sp_rename`, et les valeurs par défaut sont des contraintes nommées (`DF_table_colonne`) que dblumi supprime et recrée pour vous. L’ordre des colonnes se modifie sur MySQL et sur les nouvelles tables.
- **Index** : listez les index avec leurs colonnes dans l’ordre, leur unicité et leur méthode. Ajoutez-les, modifiez-les (suppression + création) ou supprimez-les. Les options dépendent de la base : méthode (`USING btree/gin/…`), `WHERE` partiel et `CONCURRENTLY` sur PostgreSQL ; `NONCLUSTERED`, `INCLUDE` et filtre sur SQL Server. Les index sur expression s’affichent en lecture seule et peuvent seulement être supprimés.
- **Clés étrangères** : listez les clés étrangères, puis ajoutez-les, modifiez-les ou supprimez-les. Choisissez la table référencée et ses colonnes dans le schéma, et réglez ON DELETE et ON UPDATE (Oracle n’a pas d’ON UPDATE).
- **Triggers** : listez les triggers avec leur moment, leurs événements et leur état, et lisez leur définition. Créez-en un à partir d’un modèle adapté à votre base (sur PostgreSQL, le modèle contient la fonction trigger et le trigger), modifiez-le (suppression + création) ou supprimez-le. Activez ou désactivez un trigger sur PostgreSQL, SQL Server et Oracle.
- **Options** : options de table sur PostgreSQL et MySQL.

Rien ne s’exécute avant votre confirmation. Chaque modification devient du DDL avec les identifiants quotés selon votre base. Relisez-le dans l’aperçu SQL, avec les éventuels avertissements, puis glissez pour appliquer. Les instructions s’exécutent une par une par la route de requête habituelle, donc les garde-fous et l’historique s’appliquent. Si l’une échoue, dblumi vous dit combien ont déjà été appliquées.

Limites : sur SQLite, les modifications qui exigent de reconstruire la table (changer le type d’une colonne, la clé primaire ou une clé étrangère) sont signalées par un avertissement et ne sont pas générées. MySQL et SQLite ne peuvent pas désactiver un trigger. Changer l’identité d’une colonne existante sur SQL Server ou Oracle est seulement signalé par un avertissement. L’introspection des index exige PostgreSQL 11+ et Oracle 12c+. Non disponible sur Trino, Snowflake, MongoDB et Redis.

## Vue d’ensemble

**Vue d’ensemble** dans le menu contextuel d’une base (ou d’une connexion, pour celles sans niveau base comme SQLite) ouvre la page de vue d’ensemble de cette base ; l’en-tête indique de quelle connexion › base il s’agit. `Ctrl+K` › **Vue d’ensemble** ouvre celle de la connexion active. La page a deux onglets : **Vue d’ensemble** (statistiques, utilisateurs, ERD) et **Supervision**.

### Supervision

Sur PostgreSQL, MySQL/MariaDB, SQL Server et Oracle, **Supervision** montre ce qui se passe sur le serveur, rafraîchi toutes les 5 secondes (mettez en pause ou rafraîchissez à la main) :

- **Requêtes lentes** : les requêtes en cours depuis plus d’un seuil (1 s à 5 min), les plus longues d’abord.
- **Verrous** : qui attend qui — chaque session bloquée sous celle qui tient le verrou, avec le mode et l’objet verrouillé.
- **Sessions** : toutes les sessions (sauf celle de dblumi), les actives seulement par défaut, avec **Cette base seulement** et un filtre texte.

Chaque requête se déplie, se copie ou s’ouvre dans l’éditeur. **Annuler la requête** (PostgreSQL, MySQL/MariaDB) et **Tuer la session** (aussi SQL Server et Oracle) demandent un glisser pour confirmer et sont réservés à ceux qui gèrent la connexion (propriétaire, administrateur, **Gérer les connexions**). Voir les sessions demande les droits de la base pour les lire (`pg_read_all_stats`, `PROCESS`, `VIEW SERVER STATE`, `SELECT_CATALOG_ROLE`…). Les autres bases indiquent que la supervision n’est pas disponible.

## Diagramme ERD

La page Vue d'ensemble inclut un diagramme entite-relation de votre base de donnees. Il affiche toutes les tables et leurs colonnes d'un coup d'oeil, avec une flèche par clé étrangère.

- **Glissez** les tables pour les disposer : leurs positions sont retenues par connexion et par base (dans le navigateur). **Disposition auto** place les tables référencées à gauche des tables qui pointent vers elles.
- **Exporter** enregistre le diagramme en PNG ou en SVG, dans le thème courant.
- **Constructeur de requêtes** ouvre le [constructeur visuel](../query-builder/) sur la même base.

### Modifier le schéma depuis le diagramme

Sur PostgreSQL, MySQL/MariaDB, SQLite, SQL Server et Oracle, **Modifier** transforme le diagramme en éditeur de schéma :

- **Nouvelle table** — un nom, puis les colonnes avec type, valeur par défaut, NULL autorisé et clé primaire.
- **+** dans l’en-tête d’une table ajoute une colonne ; survolez une colonne pour la **modifier** (nom, type, NULL, valeur par défaut) ou la **supprimer** ; la corbeille de l’en-tête **supprime la table**.
- **Glissez d’une colonne vers une autre** pour créer une clé étrangère. La boîte de dialogue indique quelle table porte la clé (**Inverser** pour changer de sens), permet d’ajouter des paires de colonnes, de nommer la contrainte et de choisir ON DELETE / ON UPDATE.
- **Cliquez une relation** pour supprimer sa clé étrangère.

Rien ne s’exécute directement : chaque action affiche le SQL généré (à copier ou ouvrir dans l’éditeur si vous préférez), puis l’exécute par le chemin habituel des requêtes, donc avec les garde-fous de la connexion. Les changements destructifs (suppressions) demandent un glissement de confirmation, et un avertissement de garde-fou une confirmation de plus. Le diagramme se rafraîchit une fois la modification appliquée.

Limites propres aux bases :

- SQLite ne sait pas modifier une colonne (seulement la renommer) ni ajouter ou supprimer une clé étrangère sur une table existante : recréez la table.
- MySQL change le type ou le NULL d’une colonne avec `MODIFY COLUMN`, qui redéfinit toute la colonne : renseignez à nouveau la valeur par défaut dans la boîte de dialogue, sinon elle est perdue.
- SQL Server stocke une valeur par défaut comme une contrainte nommée : retirez-la depuis l’éditeur de structure.
- Oracle n’a pas d’action ON UPDATE.
