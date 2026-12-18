# Bench 2 : mini WordPress (Rust pur vs Axum vs Laravel Rust)

Date : 2026-12-16 · Windows 10, 16 threads · Rust 1.99.1 · Spec : [SPEC.md](SPEC.md) · Données brutes : `results.json` (compilation et performances), `tokens.json` (coûts)

Le projet est un blog multi-auteurs : inscription, connexion et déconnexion ; sessions ou tokens ; droits réservés au propriétaire ; validation ; limitation des tentatives de connexion ; articles, commentaires et tags reliés entre eux ; pagination ; slugs ; une tâche de fond en file d'attente ; deux pages HTML rendues par template avec échappement.

Les trois projets ont été installés et compilés jusqu'au hello world avant le chrono. Chacun a ensuite été codé par un sous-agent Opus 5.5 (effort low), à l'aveugle, avec le même prompt. Les trois passent **83/83** au test de conformité, vérifié par moi après coup.

## Synthèse

| Critère | Rust pur (hyper) | Axum | Laravel Rust |
|---|---|---|---|
| **Temps de dev** | 5 min 00 s | **4 min 02 s** | 6 min 01 s |
| Appels API au modèle | 22 | **20** | 30 |
| Compilations lancées par l'agent | 8 | 6 | **5** |
| **Coût réel du dev** | 1,40 $ | **1,21 $** | 1,97 $ |
| Lignes écrites (hors blancs) | 653 | 711 | 700 |
| Fichiers touchés | 1 (`main.rs`) | 1 (`main.rs`) | 21 (modèles, handlers, policies, job, migration, vues) |
| **Compil. à froid, release** | **46 s** | 50 s | 3 min 28 s |
| Compil. à froid, debug | **30 s** | 34 s | 91 s |
| Compil. incrémentale, release*** | **7,1 s** | 7,7 s | 20,1 s |
| Compil. incrémentale, debug*** | **2,8 s** | 2,9 s | 7,2 s |
| Taille du binaire | **5,8 Mo** | 6,0 Mo | 47 Mo |
| Processus | 1 | 1 | 2 (serveur + worker) |
| RAM au repos / après la charge | **8 / 32 Mo** | 9 / 34 Mo | 34 / 103 Mo (2 processus) |
| Erreurs 500 au remplissage de la base** | **50** | 0 | 2 |

\*** Mesure faite en modifiant `src/main.rs`. Dans les projets Rust, ce fichier contient toute l'application, donc tout est recompilé. Chez Laravel Rust, il ne fait que 5 lignes et le code vit dans la bibliothèque `app`, qui n'est pas recompilée. Pour une mesure comparable, j'ai modifié un handler (`src/http/handlers/posts.rs`) : ce sont les chiffres du tableau. En modifiant seulement son `main.rs`, il recompile en 5,5 s (debug) et 4,5 s (release).

\** Remplissage de la base via l'API, 20 requêtes en parallèle : 20 utilisateurs, 300 articles, 1 500 commentaires. Chaque erreur 500 a été réessayée (jusqu'à 5 fois). À cause de ces erreurs, Rust pur a mis 46 s à remplir la base, contre 1,3 s pour Axum et 2,4 s pour Laravel Rust.

## Coût du dev détaillé (vrais tokens, tarif Opus 5.5)

Tarifs en $ par million de tokens : 4 en entrée, 20 en sortie, 0,20 en lecture de cache, 5 en écriture de cache sur 5 min.

| | Rust pur | Axum | Laravel Rust |
|---|---|---|---|
| Tokens traités | 1,92 M | 1,67 M | 3,69 M |
| Lecture de cache | 1 786 137 (93 %) · 0,36 $ | 1 550 596 (93 %) · 0,31 $ | 3 502 966 (95 %) · 0,70 $ |
| Écriture de cache | 102 752 (5 %) · 0,51 $ | 93 322 (6 %) · 0,47 $ | 160 738 (4 %) · 0,80 $ |
| Sortie | 26 538 (1,4 %) · 0,53 $ | 21 676 (1,3 %) · 0,43 $ | 23 474 (0,6 %) · 0,47 $ |
| Entrée non cachée | 44 · ~0 $ | 40 · ~0 $ | 60 · ~0 $ |
| **Total** | **1,40 $** | **1,21 $** | **1,97 $** |

Laravel Rust coûte plus cher parce que l'agent fait plus d'allers-retours (30 appels contre 20 à 22), et chaque appel relit tout le contexte. Il a pourtant écrit à peu près autant de tokens que les autres.

## Rapidité finale (oha, 64 connexions, 10 s, médiane de 3 runs, base peuplée)

| Scénario | Rust pur | Axum | Laravel Rust |
|---|---|---|---|
| `GET /api/posts?page=2` (pagination + auteurs + tags + comptages) | 4 849 req/s · p99 14,7 ms | 4 812 · p99 15,0 | **8 168** · p99 9,0 |
| `GET /api/posts/{slug}` | 10 421 · p99 7,3 | 8 577 · p99 8,5 | **16 360** · p99 4,8 |
| `GET /api/tags` (agrégation) | **13 176** · p99 5,5 | 13 106 · p99 5,8 | 5 177 · p99 14,2 |
| `GET /` (HTML, 10 derniers articles) | **32 988** · p99 2,4 | 10 740 · p99 7,0 | 1 256 · p99 125,5 |
| `GET /posts/{slug}` (HTML + commentaires) | **10 497** · p99 6,9 | 5 646 · p99 13,0 | 1 073 · p99 158,1 (1 erreur 500) |
| `GET /api/me` (authentifié) | 23 815 · p99 3,2 | 23 568 · p99 3,2 | **25 609** · p99 3,8 |
| `POST /api/posts/{slug}/comments` (authentifié) | 2 107 · p99 81,5 | 2 104 · p99 86,4 | **2 331** · p99 84,1 |

## Lecture

- **Sur l'API JSON, Laravel Rust est le plus rapide** : jusqu'à 1,7× sur la liste paginée et 1,6 à 1,9× sur la lecture d'un article. Il est aussi devant sur `/api/me` et la création de commentaire. Son driver SQLite et son ORM font mieux que le SQL écrit à la main avec sqlx par les deux autres agents. Le surcoût fixe d'environ 1,3 ms par requête, mesuré au bench 1, ne pèse plus dès qu'il y a de vraies requêtes en base.
- **Sur les pages HTML, Laravel Rust s'effondre** (1 100 à 1 300 req/s, p99 de 125 à 160 ms). Ce n'est pas le template : les routes web créent une session pour chaque visiteur anonyme. Le framework pose les cookies `laravel_session` et `XSRF-TOKEN` et, avec le stockage des sessions en base par défaut, écrit une ligne dans SQLite à chaque requête. Un vrai navigateur réutilise son cookie, mais un robot ou un visiteur qui arrive pour la première fois paie ce coût. Passer les sessions en cookie ou en cache, ou désactiver la session sur les pages publiques, devrait le régler (non testé).
- **Sur `/api/tags`, Laravel Rust est 2,5× plus lent.** C'est probablement l'agrégation passée par l'ORM, contre une seule requête SQL `GROUP BY` écrite à la main dans les projets Rust.
- **Rust pur et Axum sont à égalité sur l'API.** Rust pur va 2 à 3× plus vite sur le HTML, mais c'est la façon dont chaque agent a écrit ses requêtes pour les pages qui joue. Les deux utilisent le même moteur de template, minijinja.
- **Robustesse** : Rust pur a renvoyé 50 erreurs 500 sur des écritures simultanées. Ses transactions SQLite commencent en lecture puis passent en écriture, ce qui provoque des conflits de verrou que le `busy_timeout` ne rattrape pas (cause probable). Axum : 0 erreur. Laravel Rust : 2 erreurs au remplissage et 1 sur la page article sous charge.
- **Fonctionnellement, Laravel Rust est le plus complet.** C'est le seul à avoir un vrai worker de file d'attente séparé, une file persistée en base, des tokens hachés en SHA-256 et des policies d'autorisation. Les deux autres agents ont mis la file dans le processus serveur et stocké les tokens de session en clair dans la base.
- **Compilation** : Laravel Rust reste très lent au premier build (3 min 28 s, 4× plus). En incrémental, après modification d'un handler, il lui faut 7,2 s en debug et 20,1 s en release, contre environ 3 s et 7 s pour les projets Rust : 2,5 à 3× plus lent.

## Comparaison avec le bench 1 (API Todo minuscule)

| | Rust pur | Axum | Laravel Rust |
|---|---|---|---|
| Temps de dev, bench 1 → bench 2 | 1 min 12 → 5 min 00 (×4,2) | 1 min 05 → 4 min 02 (×3,7) | 3 min 17 → 6 min 01 (**×1,8**) |
| Coût réel, bench 1 → bench 2 | 0,51 → 1,40 $ (×2,8) | 0,47 → 1,21 $ (×2,6) | 0,90 → 1,97 $ (**×2,2**) |

Plus le projet est riche, plus l'écart se resserre. Laravel Rust passait de 3× plus lent à développer qu'Axum sur l'API Todo à 1,5× sur le blog, et de 1,9× plus cher à 1,6×. Ses fonctionnalités intégrées (auth, file d'attente, policies, vues) commencent à rentabiliser son surcoût d'apprentissage.

## Limites

- Un seul agent par stack : la variance d'un agent d'un run à l'autre n'est pas mesurée.
- Les 3 agents ont codé en parallèle sur la même machine.
- oha tourne sur la même machine que les serveurs, et le bruit d'un run à l'autre est d'environ 5 %.
- Le hachage des mots de passe diffère (argon2id par défaut côté Rust, bcrypt à 12 tours côté Laravel). La connexion n'a donc pas été mesurée en charge.
