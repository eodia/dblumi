---
title: Tâches planifiées
---

Le serveur peut sauvegarder une base, exécuter un script SQL ou tester une collection d'API selon une planification — sans navigateur ouvert.

Ouvrez **Tâches planifiées** depuis le menu utilisateur (en haut à droite), ou faites un clic droit sur une connexion ou une base dans l'explorateur › **Planifier une sauvegarde…** pour en préparer la sauvegarde. Les tâches s’exécutent sur le serveur : elles sont réservées aux **administrateurs**, seuls à les voir, créer, lancer et télécharger ; ils voient toutes les tâches, avec leur propriétaire. Une tâche dont le propriétaire n’est plus administrateur est désactivée à sa prochaine exécution.

## Types de tâche

- **Sauvegarde** : exporte les tables d'une connexion (et d'une base) dans un fichier, comme le menu **Dump** de l'explorateur — structure seule ou structure et données, toutes les tables ou une sélection, avec compression gzip en option. Les bases SQL donnent un fichier `.sql`, MongoDB un script mongosh `.js`, Redis un fichier redis-cli.
- **Script SQL** : exécute un script d'une ou plusieurs instructions sur la connexion et note combien d'instructions ont tourné et combien de lignes elles ont touchées. Il s'arrête à la première instruction en erreur. Enregistrer la tâche vaut confirmation des instructions que les garde-fous demanderaient sinon de confirmer.
- **Collection d'API** : lance une [collection d'API](/dblumi/fr/features/api-client/#tests-automatisés) — entière ou un seul dossier — avec un environnement et un jeu de données facultatifs, et l'option d'arrêter au premier échec. L'exécution échoue dès qu'une requête ou une assertion échoue ; son message donne les requêtes et assertions réussies et le premier échec. Chaque exécution garde son rapport **JUnit XML**, téléchargeable depuis l'historique. Les scripts JavaScript ne sont pas exécutés sur le serveur.

La tâche s'exécute au nom de son propriétaire : la connexion (ou la collection) est résolue avec ses droits à chaque exécution. Si le propriétaire n'a plus accès à la connexion (connexion supprimée, partage retiré), l'exécution échoue et la tâche est désactivée.

## Planification

Choisissez un préréglage — toutes les heures, tous les jours, du lundi au vendredi, toutes les semaines, tous les mois à une heure donnée — ou saisissez une **expression cron** à cinq champs :

```
┌ minute (0-59)
│ ┌ heure (0-23)
│ │ ┌ jour du mois (1-31)
│ │ │ ┌ mois (1-12 ou JAN-DEC)
│ │ │ │ ┌ jour de la semaine (0-6 ou SUN-SAT, 7 = dimanche)
* * * * *
```

Chaque champ accepte `*`, une valeur, des listes (`1,15`), des intervalles (`1-5`) et des pas (`*/15`, `0-30/10`). Comme avec cron, quand le jour du mois et le jour de la semaine sont tous deux restreints, l'un ou l'autre suffit. Exemples : `0 2 * * *` tous les jours à 02:00, `30 6 * * 1-5` en semaine à 06:30, `0 */4 * * *` toutes les 4 heures.

La planification se lit dans le **fuseau horaire** de la tâche (un nom IANA comme `Europe/Paris` ; le formulaire propose celui du navigateur, l'API prend `UTC` par défaut) : une sauvegarde quotidienne à 02:00 reste à 02:00 heure locale aux changements d'heure. Le formulaire affiche un résumé lisible et les prochaines exécutions.

Le serveur cherche les tâches dues toutes les 30 secondes. Une exécution manquée pendant l'arrêt du serveur a lieu une fois au démarrage, puis la planification reprend. **Exécuter maintenant** lance une tâche tout de suite, quelle que soit sa planification, même désactivée. Une exécution est limitée à 3 heures.

## Historique, fichiers et rétention

**Historique** liste les 100 dernières exécutions d'une tâche avec leur date, leur statut, leur message et, pour les sauvegardes et les collections d'API, le fichier (dump ou rapport JUnit) et sa taille, avec un lien de téléchargement (pour le propriétaire et les administrateurs seulement).

Les sauvegardes et les rapports sont écrits dans `BACKUP_DIR/<id de la tâche>/` — par défaut `backups/` à côté du catalogue SQLite (`/data/backups` dans l'image Docker). **Fichiers conservés** fixe le nombre de fichiers gardés par tâche : les plus anciennes sont supprimées après chaque exécution. Supprimer une tâche supprime son historique et ses fichiers de sauvegarde.

## Plusieurs serveurs

Avec plusieurs réplicas de dblumi sur le même catalogue, chaque exécution due n'est prise que par un seul réplica. Mettez `TASKS_WORKER=false` sur les réplicas qui ne doivent pas exécuter de tâches ; `BACKUP_DIR` doit alors être un stockage partagé pour que les téléchargements fonctionnent depuis chaque réplica. Voir [Variables d'environnement](/dblumi/fr/self-hosting/environment-variables/#tâches-planifiées).
