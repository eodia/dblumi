# dblumi — serveur

Le serveur de dblumi, en Rust (axum). Il sert l'API, le WebSocket
collaboratif et l'application web compilée (`src/web/dist`). Il remplace
l'API Node/Hono depuis la 0.3.0 et reprend son contrat à l'identique.

## Compatibilité avec la 0.2.x

Une instance passe de Node à Rust sans que personne s'en aperçoive :

| Contrat | Détail |
|---|---|
| Catalogue | le même fichier SQLite, les migrations drizzle de `migrations/`, embarquées au build, la même table `__drizzle_migrations` |
| Jetons | JWT HS256 de `jose`, mêmes claims, même ordre, 7 jours ; cookie `dblumi_token` |
| Mots de passe | argon2id avec les paramètres de `@node-rs/argon2` |
| Secrets | AES-256-GCM, `iv(12) + tag(16) + texte chiffré` |
| Erreurs | problem+json `{type, title, status}`, erreurs zod `{success:false, error:{issues, name:"ZodError"}}` |
| En-têtes | `secureHeaders` de Hono |

La migration `0011` utilise `ALTER COLUMN … TO …`, une extension libsql que
SQLite n'a pas. Le serveur l'applique comme libsql : il réécrit la définition
de la colonne dans le schéma.

Les jeux de test `jwt`, `password` et `crypto` ont été produits par le code
Node : un jeton, un hash ou un secret créé en 0.2.x reste valide.

## Catalogue PostgreSQL

Avec `DATABASE_URL`, le catalogue est dans PostgreSQL (16+) au lieu du fichier
SQLite. Les requêtes restent écrites une fois, pour SQLite : `base/src/db/translate.rs`
les traduit (`?` → `$n`, `LIKE` → `ILIKE`, NULL en tête des `ORDER BY` croissants,
`LIMIT` négatif = sans limite) et les valeurs se lisent avec les conversions de
SQLite. Le schéma PostgreSQL (`migrations/postgres/`) reprend celui de SQLite
colonne pour colonne : entiers `bigint`, textes `COLLATE "C"`, dates en texte UTC.
Ses migrations sont suivies dans `__dblumi_migrations`.

`dblumi-server import-sqlite [chemin]` recopie un catalogue SQLite dans un
PostgreSQL vide, en une transaction.

## Organisation

| Crate | Rôle |
|---|---|
| `base` | configuration, catalogue, migrations, authentification, jetons, chiffrement, erreurs, validation, IA |
| `server` | le binaire `dblumi-server`, l'authentification, les réglages, l'application web |
| `driver` | le contrat commun des pilotes |
| `drv-*` | un pilote par moteur : PostgreSQL, MySQL/MariaDB, SQLite, SQL Server, Oracle, MongoDB, Redis, Snowflake, Trino |
| `engine` | connexions, requêtes, schéma, dumps |
| `saved` | requêtes enregistrées, versions, partage, collaboration Yjs |
| `admin`, `dbusers`, `oauth` | administration, utilisateurs des bases, Keycloak/GitHub/Google |
| `copilot`, `transfer`, `docs` | copilot IA, import et synchronisation, OpenAPI |

## Ajouter une migration

Deux fois, une par catalogue :

- SQLite : un fichier `NNNN_nom.sql` dans `migrations/` (instructions séparées par
  `--> statement-breakpoint`) et une entrée dans `migrations/meta/_journal.json` ;
- PostgreSQL : un fichier `NNNN_nom.sql` dans `migrations/postgres/`, exécuté
  d'un bloc, dans l'ordre des noms.

Elles sont embarquées au prochain build et appliquées au démarrage. Les tests
tournent sur les deux catalogues (voir plus bas).

## Variables

Celles de la documentation (`www/src/content/docs/self-hosting/environment-variables.md`), plus :

| Variable | Défaut | Rôle |
|---|---|---|
| `DBLUMI_PUBLIC_DIR` | `src/web/dist` | l'application web compilée (`/app/public` dans l'image) |

Au démarrage, le serveur lit le `.env` du répertoire courant ; les variables
déjà définies l'emportent.

## Lancer en local

Depuis la racine du dépôt : `pnpm dev` (serveur sur `:3000`, Vite sur `:5173`).
Le catalogue est `./data/dblumi.db`.

`dblumi-server healthcheck` interroge `/api/health` et sort en 0 si le serveur
répond : c'est le `HEALTHCHECK` de l'image.

## Oracle

Le pilote Oracle passe par OCI (crate `sibyl`) et demande Oracle Instant Client.
Il est derrière la feature `oracle`, active dans l'image Docker :

```sh
RUSTFLAGS="-L native=/opt/oracle/instantclient" cargo build --release -p dblumi-server --features oracle
```

Sans la feature, une connexion Oracle répond que le pilote n'est pas compilé.
Instant Client 21 atteint Oracle 12.1 et plus.

## Build et tests (Windows)

La chaîne est `stable-x86_64-pc-windows-gnu`, avec MinGW dans le `PATH` :

```powershell
$env:PATH = "$env:LOCALAPPDATA\mingw64\bin;$env:PATH"
cargo test --workspace
```

Les tests d'intégration contre de vrais serveurs (PostgreSQL, MySQL, SQL Server,
MongoDB, Redis…) ne tournent que si leur variable d'adresse est définie ; voir
les `tests/` de chaque pilote.

Les tests utilisent un catalogue SQLite en mémoire ; avec
`DBLUMI_TEST_DATABASE_URL=postgres://…`, chacun a son propre schéma `t_…` dans
cette base PostgreSQL (schémas non supprimés : base jetable).

## Dépendances

Le proxy de l'entreprise bloque le téléchargement de certaines crates
(`sharded-slab`, `vcpkg`, certaines versions de `zerocopy`). C'est pourquoi on
utilise :

- `sqlite` (SQLite embarqué) au lieu de `rusqlite`, qui tire `vcpkg` ;
- `log` et un logger maison au lieu de `tracing-subscriber`.

Pour mettre à jour le `Cargo.lock` en privilégiant les versions déjà en cache :
`cargo generate-lockfile --offline`, puis `cargo fetch`.
