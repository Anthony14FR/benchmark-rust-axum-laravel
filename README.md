# Benchmark : Rust pur, Axum et Laravel Rust

Un même cahier des charges codé trois fois par des agents IA, puis mesuré : temps de dev, coût de dev, compilation et performances.

**[Lire le rapport PDF (2 pages)](report/benchmark-rust-axum-laravel.pdf)**

- **Rust pur** : [rust-lang/rust](https://github.com/rust-lang/rust) 1.99, sans framework web (seulement la bibliothèque HTTP [hyper](https://github.com/hyperium/hyper), car la bibliothèque standard n'a pas de serveur HTTP)
- **Axum** : [tokio-rs/axum](https://github.com/tokio-rs/axum) 0.8
- **Laravel Rust** : [laravel/rust-framework](https://github.com/laravel/rust-framework) 0.4 (bêta)

## Méthode

- Chaque projet a été installé et compilé jusqu'au hello world **avant** le chrono, pour que l'installation ne pénalise personne.
- Trois agents Claude Opus 5.5 (effort bas) ont codé en parallèle, avec le même prompt, sans voir le travail des autres.
- Un script de conformité valide chaque projet sur le même contrat HTTP : 35 tests pour le bench 1, 83 pour le bench 2. Les trois projets passent tous les tests.
- La charge est générée par [oha](https://github.com/hatoo/oha) avec 64 connexions. Chaque scénario prend la médiane de 3 mesures de 10 s.
- Le coût correspond aux tokens réellement consommés par chaque agent, lus dans son transcript ([tools/tokens.mjs](tools/tokens.mjs)).

Machine : Windows 10, 16 threads, Rust 1.99.1, Node 24, SQLite.

## Les deux benchs

| | Bench 1 : API Todo | Bench 2 : blog multi-auteurs |
|---|---|---|
| Dossier | [bench1-todo-api](bench1-todo-api) | [bench2-blog](bench2-blog) |
| Cahier des charges | [SPEC.md](bench1-todo-api/SPEC.md) | [SPEC.md](bench2-blog/SPEC.md) |
| Résultats détaillés | [RESULTS.md](bench1-todo-api/RESULTS.md) | [RESULTS.md](bench2-blog/RESULTS.md) |
| Contenu | CRUD sur SQLite, calcul CPU, JSON | Auth cookie et token, rate limit, articles, commentaires, tags, pagination, tâche en file d'attente, pages HTML |

## Résultats du bench 2

Version visuelle : [rapport PDF](report/benchmark-rust-axum-laravel.pdf).

| | Rust pur | Axum | Laravel Rust |
|---|---:|---:|---:|
| Temps de dev | 5 min 00 | **4 min 02** | 6 min 01 |
| Coût réel | 1,40 $ | **1,21 $** | 1,97 $ |
| Compilation release à froid | **46 s** | 50 s | 208 s |
| Binaire | **5,8 Mo** | 6,0 Mo | 47 Mo |
| Mémoire après la charge | **32 Mo** | 34 Mo | 103 Mo (2 processus) |
| Erreurs 500 en écriture concurrente | 50 | **0** | 2 |
| API, lecture d'un article (req/s) | 10 421 | 8 577 | **16 360** |
| HTML, page d'accueil (req/s) | **32 988** | 10 740 | 1 256 |

Laravel Rust a demandé plus de temps surtout parce que le modèle ne le connaissait pas : le framework est sorti le 1er décembre 2026, après ses données d'entraînement. L'agent a consulté la doc et le code source du framework 18 fois, contre 0 fois pour Axum et Rust pur. Par rapport à Axum, l'écart de temps de dev est passé de 3 fois sur le bench 1 à 1,5 fois sur le bench 2.

## Reproduire

Prérequis : Rust stable, Node 24 ou plus, `oha` dans le `PATH`. Les scripts de mesure de la mémoire utilisent PowerShell (Windows).

```sh
# Laravel Rust a besoin d'un .env (fourni pour SQLite, sans secret) et d'une clé
cd bench2-blog/laravel-rust
cp .env.example .env
cargo run --release -- key:generate
cd ..

node check.mjs 9002                    # conformité du projet qui tourne sur ce port
node reset-db.mjs                      # bases vides
node bench.mjs all                     # compilation puis charge, résultats dans results.json
```

Le bench 1 fonctionne de la même façon depuis `bench1-todo-api` (ports 8000 à 8002).

`tools/tokens.mjs` lit les transcripts de sous-agents Claude Code. Il prend le dossier des transcripts puis des paires `nom=agentId`. Les transcripts ne sont pas publiés.

## Limites

- Un seul agent par techno et par bench : la variance entre deux runs d'un même agent n'est pas mesurée.
- Les serveurs et le générateur de charge tournent sur la même machine. Le bruit de mesure est d'environ 5 %.
- Le code des trois projets est celui produit par les agents, corrigé seulement pour aligner la configuration SQLite (WAL, `synchronous=NORMAL`, 10 connexions).

## Licence

[MIT](LICENSE). Les squelettes générés par l'installeur Laravel Rust gardent leur propre `LICENSE.md`.
