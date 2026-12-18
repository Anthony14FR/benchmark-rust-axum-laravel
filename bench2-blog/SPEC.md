# Bench 2 — "Mini WordPress" (blog multi-auteurs)

Les trois projets implémentent **exactement** ce comportement. La conformité est validée par `node check.mjs <port>` (dans ce dossier).

| Projet | Dossier | Port |
|---|---|---|
| Laravel Rust | `laravel-rust/` | 9000 |
| Rust pur (hyper, sans framework web) | `rust-pur/` | 9001 |
| Axum | `axum/` | 9002 |

Fonctionnalités couvertes : auth (inscription, connexion, déconnexion, mots de passe hachés), sessions ou tokens, autorisation (propriétaire), validation, relations (users → posts → comments, posts ↔ tags), pagination, slugs, rate limiting, job asynchrone en file d'attente, pages HTML rendues par template avec échappement.

## Démarrage : `run.json` obligatoire
Chaque projet fournit un `run.json` à sa racine, utilisé par le script de bench (chemins relatifs au dossier du projet, build release déjà fait) :
```json
{ "setup": [["target/release/app.exe", "migrate", "-n"]],
  "processes": [["target/release/app.exe", "serve"], ["target/release/app.exe", "queue:work"]] }
```
`setup` : commandes lancées une fois avant le démarrage (peut être vide). `processes` : un ou plusieurs processus longs (serveur, worker de queue).
Le schéma de base de données est créé automatiquement (migration ou au démarrage) ; le serveur doit démarrer sur une base vide.

## Stockage
SQLite, fichier dans le dossier du projet. Réglages SQLite libres.

## Formats JSON
- **User** : `{"id": int, "name": str, "email": str}` — jamais le mot de passe.
- **Post** : `{"id", "title", "slug", "body", "status": "draft"|"published", "author": {"id","name"}, "tags": [str] (noms triés A→Z), "comments_count": int, "word_count": int|null, "published_at": str|null, "created_at": str, "updated_at": str}` (dates ISO 8601).
- **Comment** : `{"id", "body", "author": {"id","name"}, "created_at"}`.
- **422** : objet JSON contenant `errors` (objet `{champ: [messages]}`). D'autres clés tolérées.
- 401 / 403 / 404 / 429 : seul le statut compte.

## Authentification
- Mots de passe hachés (argon2 ou bcrypt). Jamais stockés en clair.
- Au choix : **cookie de session** (HttpOnly) **et/ou** **token Bearer**. Si la réponse de register/login contient `"token"`, le client l'envoie en `Authorization: Bearer <token>` ; il renvoie aussi toujours les cookies reçus.
- Les endpoints `/api/*` acceptent du JSON **sans jeton CSRF**.

| Méthode | Route | Succès | Erreurs |
|---|---|---|---|
| GET | `/api/hello` | 200 `Hello World` | |
| POST | `/api/register` `{name, email, password}` | 201 `User` (+ `token` optionnel), l'utilisateur est connecté | 422 : name 1..=100, email valide, unique (insensible à la casse), password ≥ 8 |
| POST | `/api/login` `{email, password}` | 200 `User` (+ `token` optionnel) | 422 identifiants faux (`errors.email`). **429** dès la 6e tentative pour le même email en 60 s (5 tentatives max / minute) |
| POST | `/api/logout` | 204, la session / le token est invalidé | 401 |
| GET | `/api/me` | 200 `User` | 401 |

## Posts
| Méthode | Route | Succès | Erreurs |
|---|---|---|---|
| GET | `/api/posts?page=&per_page=&tag=&author=` | 200 `{"data": [Post], "meta": {"page", "per_page", "total", "last_page"}}` — posts **publiés** uniquement, triés `published_at` desc puis `id` desc. `per_page` 1..=50 (défaut 10), `page` ≥ 1 (défaut 1), `tag` = slug de tag, `author` = id user. `last_page` = max(1, ceil(total / per_page)) | 422 si page/per_page/author invalides |
| GET | `/api/posts/{slug}` | 200 `Post`. Un brouillon n'est visible que par son auteur | 404 |
| POST | `/api/posts` `{title, body, status?, tags?}` | 201 `Post`. `status` défaut `draft` | 401, 422 : title 1..=200 (trim), body 1..=50000, status ∈ {draft, published}, tags = tableau de ≤ 10 chaînes de 1..=30 caractères |
| PUT | `/api/posts/{slug}` (partiel : title, body, status, tags) | 200 `Post`. `tags` remplace la liste. Le slug ne change pas | 401, 403 (pas l'auteur), 404, 422 |
| DELETE | `/api/posts/{slug}` | 204, supprime aussi ses commentaires | 401, 403, 404 |

Règles :
- **Slug** : titre en minuscules, toute suite de caractères non `[a-z0-9]` → `-`, sans `-` en début/fin. S'il existe déjà : suffixe `-2`, `-3`… Un titre sans caractère valide donne le slug `post`.
- **Tags** : nom normalisé (trim + minuscules), slug calculé comme pour un post. Créés à la volée, sans doublon.
- `published_at` est fixé la première fois que le post passe à `published`, et ne change plus.
- `comments_count` = nombre de commentaires du post.

## Commentaires et tags
| Méthode | Route | Succès | Erreurs |
|---|---|---|---|
| GET | `/api/posts/{slug}/comments` | 200 `[Comment]`, du plus ancien au plus récent | 404 si le post n'est pas visible |
| POST | `/api/posts/{slug}/comments` `{body}` | 201 `Comment` | 401, 404 (post absent ou non publié), 422 : body 1..=1000 (trim) |
| DELETE | `/api/comments/{id}` | 204 — autorisé à l'auteur du commentaire **ou** à l'auteur du post | 401, 403, 404 |
| GET | `/api/tags` | 200 `[{"name", "slug", "posts_count"}]` : tags ayant ≥ 1 post publié, `posts_count` = posts publiés, triés par nom | |

## Job asynchrone (file d'attente)
Quand un post devient publié (création en `published` ou passage à `published`), ou quand le `body` d'un post publié change, un **job** est mis en file pour calculer `word_count` = nombre de mots séparés par des espaces dans `body`. Le job tourne **hors du chemin de la requête** (worker de queue, tâche de fond). Tant qu'il n'a pas tourné, `word_count` vaut `null` (ou l'ancienne valeur). Il doit être traité en moins de 10 s.

## Pages HTML (template + échappement)
| Route | Contenu |
|---|---|
| GET `/` | 200 `text/html` : les 10 derniers posts publiés (même ordre que l'API), chacun avec son titre dans un lien `<a href="/posts/{slug}">` |
| GET `/posts/{slug}` | 200 `text/html` si publié, sinon 404 : titre dans un `<h1>`, nom de l'auteur, body, et le body de chaque commentaire |

Tout contenu utilisateur est échappé HTML (`<script>` doit apparaître comme `&lt;script&gt;`). Utiliser un moteur de template.
