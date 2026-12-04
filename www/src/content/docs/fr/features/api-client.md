---
title: Client d’API
---

dblumi embarque un client HTTP, à la façon de [Bruno](https://www.usebruno.com/) : on y range ses requêtes d’API dans des **collections**, on les envoie, on lit la réponse et on vérifie qu’elle convient. Les appels partent **du serveur dblumi**, pas du navigateur : pas de CORS, et les API du réseau interne sont joignables comme les bases.

## Créer une collection

Bouton **+** de l’explorateur › **Collection d’API**, dans le groupe API de la barre latérale de la fenêtre de connexion. Une collection a un nom, une **URL de base** facultative (disponible dans les requêtes sous `{{baseUrl}}`), un environnement (prod, recette, dev…), une couleur et un picto, la vérification du certificat TLS et un délai d’expiration (30 s par défaut).

Une collection vit dans l’explorateur comme une connexion : elle se range dans les dossiers personnels ou partagés, se colore, se duplique, se partage avec des personnes ou des groupes, et se supprime de la même façon. Elle contient des **dossiers** et des **requêtes**, chacune avec la couleur de sa méthode (GET, POST, PUT, PATCH, DELETE…).

## Éditer et envoyer une requête

Clic droit sur la collection ou un dossier › **Nouvelle requête**, ou double-clic sur une requête : elle s’ouvre dans un onglet.

- La barre du haut : méthode, URL, **environnement** actif et **Envoyer** (`Ctrl+Entrée`). `Ctrl+S` enregistre.
- **Paramètres** : la query string, synchronisée avec l’URL.
- **Corps** : JSON, texte, XML, formulaire (`x-www-form-urlencoded`), multipart (avec fichiers), GraphQL (requête et variables) ou **fichier binaire** (choisissez un fichier ou déposez-le sur la zone, 5 Mo maximum ; son type devient le `Content-Type`, sauf si vous avez mis cet en-tête). Les éditeurs du corps, des scripts et des tests sont ceux de l’éditeur SQL : plusieurs curseurs (`Ctrl+D` occurrence suivante, `Ctrl+Maj+L` toutes, `Ctrl+Alt+↑/↓`, `Ctrl+clic`), sélection en colonne avec `Alt`+glisser, `Alt+L` pour sélectionner la ligne, `Maj+Alt+↑/↓` pour la dupliquer, `Alt+↑/↓` pour la déplacer.
- **En-têtes** : les noms courants (`Content-Type`, `Authorization`…) et leurs valeurs usuelles sont suggérés pendant la saisie.
- **Authentification** : héritée, aucune, Bearer, Basic ou clé d’API (en-tête ou paramètre).
- **Variables** : avant la requête (des valeurs calculées à partir d’autres variables) et après la réponse (`res.body.token`, `res.headers['x-total']`…), gardées pour les requêtes suivantes.
- **Script** et **Tests** : du JavaScript avec l’objet `dblumi` :
  - `dblumi.vars.get/set/has/unset` — des variables gardées pour les requêtes suivantes de la collection ;
  - `dblumi.env.get/set/has/unset` — l’environnement sélectionné ;
  - `dblumi.request` (`setHeader`, `setUrl`, `setBody`…), `dblumi.response` (`status`, `body`, `headers`, `getHeader()`) ;
  - `dblumi.test()`, `dblumi.expect()` (façon chai), `dblumi.interpolate('{{x}}')`, `dblumi.sleep(ms)` ;
  - `dblumi.iteration` — `{ index, count, data }`, l’[itération du lanceur](#runner-et-jeux-de-données) en cours et sa ligne du jeu de données (`{ index: 0, count: 1, data: {} }` hors du lanceur) ;
  - `await dblumi.db.query(connexion, sql, params?, { database? })` → `{ rows, columns, rowCount, truncated }` et `await dblumi.db.one(…)` (la première ligne, ou `null`) — pour interroger une de vos bases dblumi.

  Par exemple `dblumi.vars.set('token', dblumi.response.body.access_token)`. Les scripts écrits pour Bruno (`bru.setVar`, `req`, `res`, `test()`, `expect()`) ou Postman (`pm.globals.set("token", pm.response.json().access_token)`, `pm.environment`, `pm.test`…) fonctionnent tels quels ; `pm.globals`, `pm.collectionVariables` et `pm.variables` sont les variables de la collection, et `pm.sendRequest` n’est pas disponible. Les scripts tournent dans votre navigateur, isolés dans un bac à sable sans accès au réseau ni à la page.

    `dblumi.db` vérifie en base l’effet d’un appel d’API. Par exemple, dans les **Tests** de `POST /users` :

    ```js
    const u = await dblumi.db.one('Recette', 'select * from users where email = $1', [res.body.email])
    test('utilisateur créé', () => expect(u).to.not.equal(null))
    ```

    `connexion` est le nom de la connexion (sans tenir compte de la casse) ou son identifiant. `$1`, `$2`… sont remplacés par les paramètres, écrits comme des littéraux du langage de la connexion (chaînes entre guillemets et échappées, nombres, booléens, `null`, objets en JSON) ; les connexions MongoDB gardent leur syntaxe habituelle `db.users.findOne({ email: $1 })`. La requête passe par dblumi comme dans l’éditeur SQL : vos droits sur la connexion et ses garde-fous s’appliquent, et une instruction que les garde-fous vous demanderaient de confirmer échoue à la place. Au plus 1 000 lignes sont renvoyées (`truncated` vaut alors `true`, avec un avertissement dans la console), et les requêtes d’un script ont 30 secondes en tout.
- **Assertions** : des règles sans code, comme `res.status` `eq` `200`.
- **Docs** : une note en Markdown.

La réponse montre le statut, la durée et la taille, le corps (JSON mis en forme, images, et un **tableau** quand c’est une liste d’objets), les en-têtes, les résultats des tests et la requête telle qu’elle est partie.

Les réponses binaires restent intactes et sont prévisualisées selon leur type : images, PDF, audio et vidéo s’affichent dans le panneau ; le HTML s’affiche dans un cadre isolé (sans scripts) avec une bascule **Aperçu** / **Source** ; tout autre fichier (zip, docx…) a une carte avec son type, sa taille, son nom et un dump hexadécimal des 512 premiers octets. **Télécharger** reprend le nom donné par `Content-Disposition`, ou une extension qui correspond au type ; **Copier** copie le base64. Dans les scripts et les tests, `res.body` vaut `null` pour une réponse binaire : utilisez `res.bodyBase64` (absent au-delà de 5 Mo) et `res.size` / `res.getSize()` (aussi sur `dblumi.response`, et `pm.response.responseSize`).

Les dossiers et la collection ont leurs propres en-têtes, authentification, variables, scripts et tests, appliqués à toutes les requêtes qu’ils contiennent.

**Générer avec Copilot** écrit une requête à partir d’une description — avec, si vous le demandez, des variables tirées de la réponse, des assertions, des scripts et des tests qui utilisent l’API `dblumi` — quand l’[IA est configurée](/dblumi/fr/features/ai-copilot/).

## Environnements et variables

Clic droit sur la collection › **Environnements…**. Chaque environnement a ses variables ; une variable **secrète** est chiffrée sur le serveur, n’est jamais renvoyée au navigateur et est masquée dans l’historique et la requête affichée.

**Valeurs personnelles.** La colonne **Valeur personnelle** (variables de collection et de chaque environnement) permet de définir votre propre valeur pour une variable : elle est chiffrée sur le serveur, jamais réaffichée, et remplace la valeur partagée pour vos envois uniquement — personne d’autre ne la voit ni ne l’utilise, même un autre membre de la collection. Le droit de lecture suffit : un utilisateur en lecture seule peut appeler l’API avec son propre jeton. Une valeur personnelle est toujours traitée comme un secret (masquée dans l’écho de la réponse et l’historique). Laissez vide la valeur partagée d’un secret pour signifier « chacun la sienne » : la ligne affiche alors **Valeur personnelle requise** tant que vous n’avez pas défini la vôtre, et l’envoi est bloqué avec un message qui nomme les `{{variables}}` manquantes. Les valeurs personnelles s’appliquent aux variables de collection et d’environnement existantes et actives (pas aux variables de dossier) ; elles disparaissent avec votre compte, l’environnement ou la collection. Les exécutions planifiées utilisent les valeurs personnelles du propriétaire de la tâche.

Le bouton œil révèle un secret pendant la saisie ; un secret enregistré n’est jamais affiché. Quand l’onglet **Auth** ou **En-têtes** contient un identifiant en clair (jeton bearer, mot de passe basic, clé d’API, en-tête `Authorization`…), **Convertir en secret** le déplace dans une nouvelle variable secrète de la collection et le remplace par `{{nom}}`.
On s’en sert avec `{{nom}}` dans l’URL, les paramètres, les en-têtes, le corps et l’authentification. Quand un nom est défini à plusieurs endroits, le plus proche l’emporte : variables posées par un script ou après une réponse, puis variables de la requête, puis dossiers (le plus proche d’abord), puis environnement, puis collection, puis `{{baseUrl}}` — l’ordre de Bruno : un dossier peut surcharger une valeur de l’environnement pour les requêtes qu’il contient. Les environnements appartiennent à la collection : celui qui est sélectionné vaut pour tous ses dossiers. Des variables dynamiques existent aussi : `{{$guid}}`, `{{$timestamp}}`, `{{$isoTimestamp}}`, `{{$randomInt}}`. Une variable connue s’affiche en vert, une inconnue en rouge ; la survoler montre sa valeur.

## Lancer une collection

Clic droit sur la collection ou un dossier › **Lancer…** : les requêtes partent les unes après les autres, avec l’environnement choisi, et le lanceur montre pour chacune le statut, la durée et les tests réussis ou échoués.

## Runner et jeux de données

Le lanceur est un vrai lanceur de tests d’API :

- **Itérations** répète tout le lancement (sans jeu de données), **Délai** attend entre deux requêtes, et **Arrêter au premier échec** s’arrête dès qu’une requête échoue (erreur HTTP, test ou assertion en échec, erreur de script).
- Les résultats sont groupés par itération, avec un résumé (requêtes, tests réussis et en échec, durée) et un filtre **Tout** / **Échecs**. **Relancer les échecs** relance seulement les requêtes en échec, dans leur itération.
- **Rapport** exporte les résultats en **JUnit XML** (une suite de tests par itération, pour une CI) ou en **page HTML** autonome.

Un **jeu de données** alimente le lanceur : une itération par ligne. Pendant son itération, chaque colonne devient la variable `{{colonne}}`, prioritaire sur toutes les autres (variables d’exécution, de la requête, des dossiers, de l’environnement, de la collection). Dans les scripts, `dblumi.iteration.data.colonne` donne la valeur, `dblumi.iteration.index` l’itération (à partir de 0) et `dblumi.iteration.count` leur nombre.

Par exemple, avec ce jeu de données :

```csv
email,motDePasse
alice@exemple.fr,s3cret
bob@exemple.fr,azerty
```

la requête de connexion dont le corps est `{ "login": "{{email}}", "password": "{{motDePasse}}" }` part une fois pour Alice, puis une fois pour Bob.

Clic droit sur la collection › **Jeux de données…** (ou **Gérer les jeux de données** dans le lanceur) pour créer, renommer, dupliquer et supprimer des jeux de données. Chacun est un tableau modifiable :

- ajouter, renommer (double-clic sur l’en-tête), déplacer (glisser l’en-tête) et supprimer des colonnes ; ajouter et supprimer des lignes ;
- modifier les cellules au clavier : flèches, **Tab**, **Entrée** ou **F2** pour éditer, la frappe remplace la valeur, **Suppr** l’efface, **Ctrl+C** copie ;
- **coller un bloc copié depuis Excel** ou un tableur : il remplit le tableau à partir de la cellule sélectionnée et ajoute les lignes et colonnes nécessaires (sur un tableau vide, sa première ligne donne les noms de colonnes) ;
- **déposer un fichier** sur le tableau, ou l’**Importer** : CSV (séparateur `;`, `,` ou tabulation détecté, valeurs entre guillemets acceptées), JSON (tableau d’objets) ou Excel `.xlsx` (première feuille). Quand le tableau a déjà des lignes, choisissez **Remplacer** ou **Ajouter les lignes** ;
- **Exporter en CSV**, et **Enregistrer** (ou **Ctrl+S**).

Dans le lanceur, la liste **Jeu de données** propose les jeux enregistrés, ou **Importer un fichier pour ce lancement…** pour se servir d’un fichier sans l’enregistrer. Le **?** à côté résume tout cela.

Les jeux de données sont enregistrés avec la collection : ils servent donc aussi à l’exécution côté serveur (CI, tâches planifiées).

## Tests automatisés

Le serveur peut lancer une collection lui-même, sans navigateur : `POST /api/v1/api-collections/<id>/run`. Il envoie les requêtes dans le même ordre que le runner, applique les variables tirées des réponses (`vars.post`) et les **assertions** déclaratives, et renvoie un rapport JSON (synthèse, puis chaque requête avec son statut, sa durée et ses assertions). Son corps JSON, facultatif, reprend les options du runner : `folderId`, `requestIds`, `environmentId`, `datasetId` (une itération par ligne), `iterations` (de 1 à 1000), `delayMs` (plafonné à 10 s) et `stopOnFailure`. Ajoutez `?format=junit` pour obtenir à la place un rapport **JUnit XML** : une suite de tests par requête envoyée, un cas de test par assertion, les échecs avec leur message.

L’exécution se fait avec les droits de l’appelant : en lecture seule, les requêtes autres que `GET`, `HEAD` et `OPTIONS` sont ignorées. Elle accepte les [jetons d’intégration](/dblumi/fr/features/rest-api/) : une CI peut donc l’appeler. Exemple de job GitHub Actions :

```yaml
jobs:
  api-tests:
    runs-on: ubuntu-latest
    steps:
      - name: Lancer la collection d'API
        env:
          DBLUMI_TOKEN: ${{ secrets.DBLUMI_TOKEN }}
        run: |
          curl -sf -H "Authorization: Bearer $DBLUMI_TOKEN" -X POST \
            -H "Content-Type: application/json" -d '{"environmentId": "<id de l environnement>"}' \
            "https://dblumi.example.com/api/v1/api-collections/<id de la collection>/run?format=junit" \
            -o junit.xml
      - name: Publier les résultats
        uses: mikepenz/action-junit-report@v4
        if: always()
        with:
          report_paths: junit.xml
          fail_on_failure: true
```

L’appel répond `200` même quand des tests échouent : lisez `summary.failed` dans le JSON, ou les `failures` du rapport JUnit.

Une [tâche planifiée](/dblumi/fr/features/scheduled-tasks/) de type **Collection d’API** lance une collection selon une planification et garde chaque rapport JUnit.

**Limite :** les **scripts et tests JavaScript** avant requête et après réponse (`dblumi.*`, `pm.*`) ne sont pas exécutés sur le serveur ; le rapport liste les requêtes concernées dans `warnings`. Utilisez les variables tirées de la réponse et les assertions pour les vérifications qui doivent tourner en CI ou en tâche planifiée.

## Historique

Chaque envoi est noté dans votre historique de la collection (méthode, URL, statut, durée, taille ; les secrets masqués). Un clic rouvre l’appel dans un nouvel onglet.

## Importer et exporter

Clic droit sur une collection › **Importer…** (ou **+** › **Importer une collection** pour une nouvelle) accepte :

- un dossier de collection **Bruno** (fichiers `.bru`) ou son export JSON ;
- une collection **Postman** v2.0 / v2.1 (les scripts `pm.*` sont traduits au mieux) ;
- un export **Insomnia** ;
- une description **OpenAPI** 3 ou Swagger 2, en JSON ou YAML, depuis un fichier ou une **URL** (onglet **URL** : le serveur dblumi télécharge le document, jusqu’à 10 Mo) ;
- une commande **cURL** collée.

Les corps de type fichier (cURL `--data-binary @fichier` ou `-T fichier`, mode `file` de Postman, corps fichier de Bruno et d’Insomnia) deviennent le mode binaire avec seulement le nom du fichier : choisissez de nouveau le fichier avant l’envoi.

**Exporter** produit une collection Postman v2.1 ou Bruno JSON, ou un document **OpenAPI 3** (JSON ou YAML) : une variable du type `{{baseUrl}}` en tête des URL devient le serveur, les segments `:id` et `{{id}}` deviennent des paramètres de chemin, et le schéma du corps est déduit de l’exemple JSON. Les valeurs des variables secrètes ne sont jamais exportées.

### Synchroniser avec l’OpenAPI

Une collection importée depuis un OpenAPI mémorise sa source (URL ou nom du fichier) et, sur chaque requête, l’opération d’origine. Clic droit sur la collection › **Synchroniser avec l’OpenAPI…** récupère de nouveau le document (ou vous laisse choisir sa nouvelle version en fichier) et affiche les différences avant d’appliquer quoi que ce soit :

- les **nouvelles opérations** sont ajoutées, dans le dossier de leur tag ;
- les **opérations modifiées** reprennent la méthode, l’URL, les paramètres, les en-têtes et l’exemple de corps du document, mais gardent ce qui vous appartient : valeurs renseignées, en-têtes et paramètres ajoutés, authentification, scripts, tests, assertions, variables, réglages — ainsi que le corps et la documentation si vous les avez modifiés ;
- les **opérations retirées du document** sont listées décochées : cochez celles à supprimer, les autres sont conservées.

Les requêtes importées avant cette fonctionnalité sont rapprochées par méthode et URL.

## Documentation

Clic droit sur une collection › **Générer la documentation** affiche une documentation lisible de la collection : les dossiers en sections et, pour chaque requête, sa méthode, son URL, sa documentation Markdown, ses paramètres de requête, ses en-têtes, son exemple de corps et son authentification. Elle se télécharge en **Markdown**, en page **HTML** autonome (un seul fichier, qui suit le thème clair ou sombre du lecteur) ou en **OpenAPI** (JSON ou YAML). Les variables secrètes n’apparaissent que par leur nom.

## Droits

Les collections suivent les [droits](/dblumi/fr/features/permissions/) des connexions :

| Niveau | Permet |
|---|---|
| Lecture | consulter la collection et envoyer les requêtes GET, HEAD et OPTIONS |
| Écriture | modifier requêtes, dossiers et environnements, et tout envoyer |
| Gestion | paramètres de la collection, partage, suppression |

Créer une collection demande le droit de créer des connexions.
