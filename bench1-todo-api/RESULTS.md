# Benchmark : Rust pur vs Axum vs Laravel Rust

Date : 2026-12-16 · Windows 10, 16 threads · Rust 1.99.1 · Spec : [SPEC.md](SPEC.md) · Données brutes : `results.json`

Les 3 projets ont été installés et lancés jusqu'au hello world **avant** le chrono (dépendances téléchargées, caches cargo chauds). Chaque projet a ensuite été codé par un sous-agent Opus 5.5 (effort low), à l'aveugle (sans voir les autres projets), avec le même prompt. Le projet est terminé quand `check.mjs` passe à 35/35.

## Synthèse

| Critère | Rust pur (hyper) | Axum | Laravel Rust |
|---|---|---|---|
| **Temps de dev** (agent) | 1 min 12 s | **1 min 05 s** | 3 min 17 s |
| Appels d'outils | 5 | **4** | 20 |
| **Coût réel du dev** | 0,51 $ | **0,47 $** | 0,90 $ |
| Tokens traités (dont lecture de cache) | 378 k (81 %) | **297 k** (77 %) | 1 593 k (94 %) |
| Lignes ajoutées (hors blancs) | 202 | 190 | **170** |
| **Compil. à froid, debug** | **27,5 s** | 30,9 s | 84,3 s |
| **Compil. à froid, release** | **40,3 s** | 41,3 s | 198,7 s |
| Compil. incrémentale, debug (modif. de main.rs) | 2,5 s | **2,3 s** | (5,3 s, non comparable) |
| Compil. incrémentale, release (modif. de main.rs) | 4,7 s | 4,7 s | (4,3 s, non comparable) |
| Taille du binaire | **3,9 Mo** | 4,1 Mo | 44,7 Mo |
| RAM au repos / après le bench | **7,5 / 29 Mo** | 7,7 / 35 Mo | 16 / 54 Mo |

Coût réel calculé sur les compteurs de tokens du transcript de chaque agent (`tokens.json`), au tarif Opus 5.5 : 4 $ par million de tokens en entrée, 20 $ en sortie, 0,20 $ en lecture de cache, 5 $ en écriture de cache (5 min). La première version de ce rapport estimait 0,38 / 0,36 / 0,48 $ en supposant 90 % d'entrée et 10 % de sortie, ce qui était faux : environ 80 à 94 % des tokens sont des lectures de cache, et l'écriture de cache pèse près de la moitié du coût.

## Rapidité finale, run 2 : réglages SQLite alignés (oha, 64 connexions, 10 s, médiane de 3 runs, build release)

Pour ce run, les trois projets utilisent les mêmes réglages SQLite : WAL, `synchronous=NORMAL`, pool de 10 connexions (les valeurs par défaut de Laravel Rust). Chaque base repart de zéro ligne.

| Scénario | Rust pur | Axum | Laravel Rust |
|---|---|---|---|
| `GET /api/hello` | **131 996 req/s** · moy 0,48 ms · p99 1,07 | 127 464 · 0,50 · 1,10 | 35 468 · 1,80 · 3,42 |
| `GET /api/json` (100 objets) | **103 528** · 0,62 · 1,30 | 87 004 · 0,73 · 1,58 | 34 397 · 1,86 · 3,61 |
| `GET /api/compute?n=25` (CPU) | **32 340** · 1,98 · 4,19 | 26 890 · 2,38 · 12,53 | 24 340 · 2,62 · 5,38 |
| `GET /api/todos` (liste SQLite) | 12 150 · 5,26 · 6,23 | 11 589 · 5,52 · 6,76 | **28 412** · 2,25 · 2,98 |
| `GET /api/todos/{id}` | **85 813** · 0,74 · 1,20 | 75 675 · 0,84 · 1,40 | 28 358 · 2,25 · 3,55 |
| `POST /api/todos` | **5 178** · 12,16 · 12,87 (2 erreurs 500) | 5 086 · 12,47 · 15,52 | 5 166 · 12,26 · 25,63 |

Run 1, avant l'alignement (`results-run1.json`) : le POST de Rust pur plafonnait à **969 req/s** (65 ms de moyenne). Son agent avait gardé `synchronous=FULL`, le réglage par défaut de sqlx, qui synchronise le disque à chaque écriture. Une fois aligné, il passe à 5 178 req/s (×5,3).

## Lecture

- **Rust pur et Axum sont au coude-à-coude.** Axum est lui-même construit sur hyper. Sur hello, l'écart est de ±0,02 ms selon le run : au run 1, Axum menait de 5 % ; au run 2, c'est Rust pur. C'est du bruit.
- **Sur json, compute et la lecture d'un todo, Rust pur est devant au run 2** (+10 à 20 %). Ce sont des choix d'implémentation des agents, pas un surcoût d'Axum :
  - **compute** : l'agent Axum envoie le calcul de Fibonacci sur un thread bloquant (`spawn_blocking`). Ça protège les autres requêtes mais coûte un saut de thread : p99 de 12,5 ms contre 4,2 ms, et c'est reproductible sur les deux runs.
  - **json et lecture** : sur ces scénarios, Axum variait déjà de 80 à 90k req/s d'un run à l'autre. L'écart reste dans la fourchette du bruit d'une machine Windows partagée.
- **Le POST** : une fois SQLite aligné, les trois projets sont à environ 5 100 req/s. L'écriture SQLite est le goulot, pas le framework. Rust pur renvoie encore quelques erreurs 500 (2 sur 51 767), sans doute un verrou SQLite mal géré.
- **Laravel Rust** ajoute environ 1,3 ms par requête (middlewares, log de chaque requête), soit à peu près 3,7× moins de req/s sur les endpoints sans base.
- **Laravel Rust est 2,3× plus rapide sur la liste SQLite, même avec les mêmes réglages.** Il a son propre driver basé sur rusqlite (avec cache de requêtes préparées), alors que les deux autres projets utilisent sqlx. Sur une requête qui renvoie plusieurs lignes, ce driver fait mieux que sqlx-sqlite.
- **Laravel Rust coûte cher au premier build** (3 min 19 s à froid en release, binaire de 45 Mo). Son chiffre incrémental n'est pas comparable : modifier `main.rs` ne recompile que l'édition des liens chez lui, alors que dans les projets Rust ce fichier contient toute l'application.
- **Le temps de dev de Laravel Rust** a été 3× plus long à cause de frictions avec le framework (bêta 0.4). Il renvoyait 400 au lieu de 422 sur un JSON mal formé et sur les paramètres de requête invalides, et `Valid<T>` acceptait `"yes"` comme booléen. L'agent a dû contourner sa validation. Le code reste le plus court.

## Limites

- Un seul agent par stack : la variance d'un LLM n'est pas mesurée. Il faudrait 3 à 5 runs par stack pour conclure.
- Les 3 agents ont codé en parallèle sur la même machine, donc leurs temps d'attente de compilation se sont gênés un peu les uns les autres.
- oha tourne sur la même machine que les serveurs.
