---
title: Installation
---

dblumi est auto-heberge. La methode recommandee est d'utiliser Docker.

## Prerequis

- Docker et Docker Compose
- Une base de données PostgreSQL, MySQL, SQL Server, Oracle, SQLite, Trino, Snowflake, MongoDB ou Redis à laquelle se connecter

## Docker Compose (recommande)

Creez un fichier `docker-compose.yml` :

```yaml
services:
  dblumi:
    image: eodia/dblumi:latest
    ports:
      - "3000:3000"
    environment:
      - JWT_SECRET=votre-secret-ici
    volumes:
      - dblumi-data:/data

volumes:
  dblumi-data:
```

Puis lancez :

```bash
docker compose up -d
```

dblumi sera accessible sur `http://localhost:3000`.

Les [sauvegardes planifiées](/dblumi/fr/features/scheduled-tasks/) sont écrites par défaut dans `backups/` du même volume (`BACKUP_DIR`) ; montez-y un autre volume pour les séparer.

## Catalogue PostgreSQL (facultatif)

dblumi garde ses propres données dans un fichier SQLite du volume. Pour les garder dans PostgreSQL, donnez dans `DATABASE_URL` une base PostgreSQL 16+ à vous :

```yaml
    environment:
      - DATABASE_URL=postgres://dblumi:motdepasse@pg.example.com:5432/dblumi
```

Ou démarrez-en une à côté de dblumi avec l'overlay du dépôt, `POSTGRES_PASSWORD` défini dans `.env` :

```bash
docker compose -f docker-compose.yml -f docker-compose.postgres.yml up -d
```

Les tables sont créées au démarrage. Un catalogue SQLite existant se recopie une fois avec `dblumi-server import-sqlite` ; voir les [variables d'environnement](/fr/self-hosting/environment-variables/#base-du-catalogue).

## Premier lancement

Au premier lancement, vous serez invite a creer un compte administrateur. Ce compte rejoint le groupe **Administrateurs** : il a tous les droits, pour gérer utilisateurs, groupes, permissions et connexions.

## Etape suivante

[Ajouter votre premiere connexion →](/fr/guides/first-connection/)
