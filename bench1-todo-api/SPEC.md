# Spec commune — Todo API

Les trois projets implémentent **exactement** cette API. Elle est validée par `node check.mjs <port>`.

| Projet | Dossier | Port |
|---|---|---|
| Rust pur (hyper, sans framework) | `rust-pur/` | 8001 |
| Axum | `axum/` | 8002 |
| Laravel Rust | `laravel-rust/` | 8000 |

## Stockage
- SQLite, un fichier propre au projet.
- Table `todos` : `id` INTEGER PK autoincrement, `title` TEXT NOT NULL, `completed` BOOLEAN NOT NULL default false, `created_at` TEXT (timestamp, ISO 8601).
- La table est créée automatiquement au démarrage (ou via migration pour Laravel Rust) ; le serveur démarre sur une base vide ou existante.

## Endpoints (tous sous `/api`, réponses JSON en `application/json` sauf hello)

| Méthode | Route | Succès | Erreurs |
|---|---|---|---|
| GET | `/api/hello` | 200 `Hello World` (text/plain) | |
| GET | `/api/todos?limit=&offset=` | 200 `[Todo, ...]` triés par `id` ASC. `limit` défaut 20, max 100 ; `offset` défaut 0 | 422 si limit/offset non entier ou hors bornes (limit 1..100, offset >= 0) |
| POST | `/api/todos` | 201 `Todo` | 422 validation |
| GET | `/api/todos/{id}` | 200 `Todo` | 404 |
| PUT | `/api/todos/{id}` | 200 `Todo` (mise à jour partielle : `title` et/ou `completed`) | 404, 422 |
| DELETE | `/api/todos/{id}` | 204 sans corps | 404 |
| GET | `/api/compute?n=` | 200 `{"n": n, "result": fib(n)}` avec fib **récursif naïf** (fib(0)=0, fib(1)=1), en u64 | 422 si n absent, non entier ou hors 0..=35 |
| GET | `/api/json` | 200 : tableau de 100 objets `{"id": i, "name": "item-i", "value": i * 1.5, "tags": ["a","b","c"]}` pour i = 1..100 | |

### Todo
```json
{ "id": 1, "title": "Acheter du pain", "completed": false, "created_at": "2026-12-16T10:00:00Z" }
```
`completed` est un booléen JSON (pas 0/1).

### Validation (POST et PUT)
- `title` : chaîne, obligatoire au POST, longueur 1..=200 après trim.
- `completed` : booléen, optionnel (défaut false au POST).
- Corps JSON invalide ou champ de mauvais type → 422.
- Format d'erreur 422 : objet JSON contenant une clé `errors` (objet), ex. `{"errors": {"title": ["..."]}}`. D'autres clés (ex. `message`) sont tolérées.
- Le corps des 404 est libre (seul le statut compte).

### Règles
- Build release, pas de logs par requête dans le chemin chaud au-delà des réglages par défaut du framework.
- Ne pas mettre en cache les réponses de `/api/compute` ni de `/api/json` : on mesure le calcul et la sérialisation.
