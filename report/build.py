# Builds the 2-page benchmark report as accessible, visual-first HTML, then printed to a tagged PDF by Chrome headless.
from pathlib import Path

T = ["rust", "axum", "lara"]
NAME = {"rust": "Rust pur", "axum": "Axum", "lara": "Laravel Rust"}


def fmt(n):
    return f"{n:,}".replace(",", " ")


def key(t):
    return f'<span class="key {t}" aria-hidden="true"></span>'


def bar_table(caption, first_col, rows, lower_better):
    """Table with one inline bar per cell, scaled to the row max; best cell in bold."""
    head = "".join(f'<th scope="col">{key(t)}{NAME[t]}</th>' for t in T)
    body = []
    for label, vals, shown in rows:
        shown = shown or [fmt(v) for v in vals]
        mx, best = max(vals), (min(vals) if lower_better else max(vals))
        tds = []
        for t, v, s in zip(T, vals, shown):
            w = max(1.5, 100 * v / mx) if mx else 0
            cls = ' class="best"' if v == best else ""
            tds.append(f'<td{cls}><div class="cell"><span class="num">{s}</span>'
                       f'<span class="track" aria-hidden="true"><span class="bar {t}" style="width:{w:.1f}%"></span></span></div></td>')
        body.append(f'<tr><th scope="row">{label}</th>{"".join(tds)}</tr>')
    return (f'<table class="bars"><caption class="sr">{caption}</caption>'
            f'<thead><tr><th scope="col">{first_col}</th>{head}</tr></thead><tbody>{"".join(body)}</tbody></table>')


dev_table = bar_table("Développement par l'IA, plus bas est meilleur", "Plus bas = mieux", [
    ("Temps de dev", [300, 242, 361], ["5 min 00", "4 min 02", "6 min 01"]),
    ("Coût réel", [1.40, 1.21, 1.97], ["1,40 $", "1,21 $", "1,97 $"]),
    ("Appels au modèle", [22, 20, 30], None),
], True)

perf_table = bar_table("Requêtes par seconde, plus haut est meilleur", "Req/s, plus haut = mieux", [
    ("API : liste paginée", [4849, 4812, 8168], None),
    ("API : lecture d'un article", [10421, 8577, 16360], None),
    ("API : profil connecté", [23815, 23568, 25609], None),
    ("API : nouveau commentaire", [2107, 2104, 2331], None),
    ("API : liste des tags", [13176, 13106, 5177], None),
    ("HTML : page d'accueil", [32988, 10740, 1256], None),
    ("HTML : page article", [10497, 5646, 1073], None),
], False)

build_table = bar_table("Compilation et ressources, plus bas est meilleur", "Plus bas = mieux", [
    ("Compilation à froid", [46, 50, 208], ["46 s", "50 s", "208 s"]),
    ("Recompilation", [7.1, 7.7, 20.1], ["7,1 s", "7,7 s", "20,1 s"]),
    ("Binaire", [5.8, 6.0, 47], ["5,8 Mo", "6,0 Mo", "47 Mo"]),
    ("Mémoire", [32, 34, 103], ["32 Mo", "34 Mo", "103 Mo"]),
    ("Erreurs 500", [50, 0, 2], None),
], True)

SCORE = {"rust": 75, "axum": 79, "lara": 71}
TAG = {"rust": "Le plus léger", "axum": "Le plus équilibré", "lara": "Le plus complet"}
score_html = "".join(
    f'<div class="sc"><div class="scn">{key(t)}{NAME[t]}</div><div class="big">{SCORE[t]}<small>/100</small></div>'
    f'<div class="track tall" aria-hidden="true"><span class="bar {t}" style="width:{SCORE[t]}%"></span></div>'
    f'<div class="tag">{TAG[t]}</div></div>' for t in T)

PROS = {
    "rust": (["HTML le plus rapide", "Build le plus rapide", "Plus petite empreinte"],
             ["50 erreurs sous charge", "Tout écrit à la main", "Tokens en clair"]),
    "axum": (["Le plus vite codé", "Le moins cher", "Zéro erreur"],
             ["Auth et file à assembler", "File perdue au crash", "Tokens en clair"]),
    "lara": (["API JSON la plus rapide", "Auth, file, policies inclus", "Code bien structuré"],
             ["HTML lent (sessions)", "Build lourd, 47 Mo", "Bêta : quelques bugs"]),
}
pros_html = "".join(
    f'<article class="pc {t}"><h3>{key(t)}{NAME[t]}</h3>'
    f'<ul class="good" aria-label="Points forts">{"".join(f"<li>{x}</li>" for x in PROS[t][0])}</ul>'
    f'<ul class="bad" aria-label="Points faibles">{"".join(f"<li>{x}</li>" for x in PROS[t][1])}</ul></article>' for t in T)

VERDICT = {"axum": "Livrer vite un projet petit ou moyen", "lara": "Un produit appelé à grossir, après la 1.0",
           "rust": "Un micro service minimal et très sobre"}
verdict_html = "".join(f'<div class="vd {t}"><b>{NAME[t]}</b>{VERDICT[t]}</div>' for t in ["axum", "lara", "rust"])

FEATURES = ["Auth", "Mots de passe hachés", "Cookie ou token", "Droits d'auteur", "Validation", "Rate limit",
            "Relations", "Pagination", "Slugs", "File d'attente", "Templates HTML", "Anti XSS"]
features_html = "".join(f"<li>{f}</li>" for f in FEATURES)

html = f"""<!DOCTYPE html><html lang="fr"><head><meta charset="utf-8">
<title>Benchmark : Rust pur, Axum et Laravel Rust</title>
<style>
@page {{ size: A4; margin: 0 }}
* {{ box-sizing: border-box; margin: 0; padding: 0 }}
:root {{ --rust:#D9661F; --axum:#0077BB; --lara:#EE3377; --ink:#111827; --mut:#374151; --line:#D1D5DB; --soft:#F3F4F6 }}
body {{ font-family: "Segoe UI", Arial, sans-serif; color: var(--ink); font-size: 9.5pt; line-height: 1.4 }}
.page {{ width: 210mm; height: 297mm; padding: 14mm 14mm 12mm; overflow: hidden; page-break-after: always; position: relative }}
.page:last-child {{ page-break-after: auto }}
.sr {{ position:absolute; width:1px; height:1px; overflow:hidden; clip: rect(0 0 0 0) }}
header {{ border-bottom: 1.5px solid var(--ink); padding-bottom: 3mm }}
h1 {{ font-size: 21pt; line-height: 1.15 }}
.lead {{ font-size: 11pt; color: var(--mut); margin-top: 1mm }}
h2 {{ font-size: 12.5pt; margin: 6mm 0 2.5mm }}
h3 {{ font-size: 11pt; margin-bottom: 2mm }}
.kpis {{ display:grid; grid-template-columns: repeat(4,1fr); gap: 3mm; margin-top: 5mm }}
.kpi {{ background: var(--soft); border-radius: 4px; padding: 3mm }}
.kpi b {{ display:block; font-size: 20pt; line-height: 1.1 }}
.feat {{ list-style: none; display:flex; flex-wrap: wrap; gap: 1.5mm }}
.feat li {{ border: 1px solid var(--line); border-radius: 3px; padding: .6mm 2.2mm; font-size: 9pt }}
.scores {{ display:grid; grid-template-columns: repeat(3,1fr); gap: 6mm }}
.scn {{ font-weight: 700; font-size: 10.5pt }}
.big {{ font-size: 34pt; font-weight: 800; line-height: 1.05 }}
.big small {{ font-size: 11pt; color: var(--mut); font-weight: 600; margin-left: 1mm }}
.tag {{ color: var(--mut); margin-top: 1.2mm }}
.key {{ display:inline-block; width: 2.8mm; height: 2.8mm; border-radius: 1px; margin-right: 1.5mm; vertical-align: -.2mm }}
.key.rust, .bar.rust {{ background: var(--rust) }} .key.axum, .bar.axum {{ background: var(--axum) }} .key.lara, .bar.lara {{ background: var(--lara) }}
.track {{ flex: 1; height: 2.6mm; display:block }}
.track.tall {{ height: 4mm; background: var(--soft); margin-top: 1.5mm }}
.bar {{ display:block; height: 100% }}
table {{ width: 100%; border-collapse: collapse }}
th, td {{ text-align: left; padding: 1.1mm 2mm; border-bottom: 1px solid var(--line); vertical-align: middle }}
thead th {{ font-size: 9pt; border-bottom: 1.5px solid var(--ink); white-space: nowrap }}
tbody th {{ font-weight: 400; width: 28% }}
td {{ width: 24% }}
td.best .num {{ font-weight: 700 }}
.cell {{ display:flex; align-items:center; gap: 2mm }}
.num {{ min-width: 16mm; text-align: right; font-variant-numeric: tabular-nums; white-space: nowrap }}
.gap td {{ width: 72% }} .gap .track {{ height: 4mm }} .num.best {{ font-weight: 700 }}
.note {{ color: var(--mut); font-size: 9pt; margin-top: 1.5mm }}
.ai {{ display:grid; grid-template-columns: auto 1fr; gap: 6mm; align-items:center; background: var(--soft); border-radius: 4px; padding: 4mm 5mm; margin-top: 4mm }}
.ai .vs {{ display:flex; gap: 5mm; text-align:center }}
.ai .vs b {{ display:block; font-size: 28pt; line-height: 1 }}
.ai .vs span {{ font-size: 8.5pt; color: var(--mut) }}
.ai p {{ font-size: 10pt }}
.pcs {{ display:grid; grid-template-columns: repeat(3,1fr); gap: 4mm }}
.pc {{ border: 1px solid var(--line); border-radius: 4px; padding: 3mm }}
.pc ul {{ list-style: none }}
.pc li {{ padding: .7mm 0 .7mm 5mm; position: relative }}
.good li::before, .bad li::before {{ content:""; position:absolute; left: 0; top: 2.2mm; width: 2.4mm; height: 2.4mm; border-radius: 50% }}
.good li::before {{ background: #15803D }}
.bad {{ border-top: 1px solid var(--line); margin-top: 1.5mm; padding-top: 1.5mm }}
.bad li::before {{ background: #B91C1C; border-radius: 0 }}
.legend {{ font-size: 8.5pt; color: var(--mut); margin-top: 1.5mm }}
.legend i {{ display:inline-block; width: 2.4mm; height: 2.4mm; margin: 0 1mm 0 3mm; vertical-align: -.2mm }}
.verdict {{ display:grid; grid-template-columns: repeat(3,1fr); gap: 4mm }}
.vd {{ border-top: 3px solid; padding-top: 2mm; font-size: 10pt }}
.vd b {{ display:block; font-size: 11pt }}
.vd.rust {{ border-color: var(--rust) }} .vd.axum {{ border-color: var(--axum) }} .vd.lara {{ border-color: var(--lara) }}
footer {{ position:absolute; bottom: 7mm; left: 14mm; right: 14mm; font-size: 8.3pt; color: var(--mut); border-top: 1px solid var(--line); padding-top: 1.5mm; display:flex; justify-content: space-between }}
</style></head><body>

<section class="page" aria-label="Page 1">
  <header>
    <h1>Benchmark : Rust pur, Axum et Laravel Rust</h1>
    <p class="lead">Un même blog codé 3 fois par une IA, puis mesuré. Décembre 2026.</p>
  </header>

  <div class="kpis">
    <div class="kpi"><b>3</b>agents Claude Opus 5.5 en parallèle</div>
    <div class="kpi"><b>83/83</b>tests réussis par chaque projet</div>
    <div class="kpi"><b>0 s</b>d'installation dans le chrono</div>
    <div class="kpi"><b>7</b>scénarios de charge, 64 connexions</div>
  </div>

  <h2>Fonctionnalités</h2>
  <ul class="feat">{features_html}</ul>

  <h2>Score pour ce projet</h2>
  <div class="scores">{score_html}</div>
  <p class="note">Critères : temps et coût de dev, performances API et HTML, compilation, robustesse, sécurité, maintenabilité.</p>

  <h2>Développement par l'IA</h2>
  {dev_table}
  <div class="ai">
    <div class="vs"><div><b style="color:var(--lara)">18</b><span>lectures de doc<br>Laravel Rust</span></div><div><b>0</b><span>Axum et<br>Rust pur</span></div></div>
    <p><b>L'IA ne connaissait pas encore Laravel Rust</b>, sorti le 1er décembre 2026. Elle a dû lire sa doc en codant. Cet écart devrait disparaître avec les prochains modèles.</p>
  </div>

  <h2>L'écart se réduit quand le projet grossit</h2>
  <table class="gap"><caption class="sr">Temps de dev de Laravel Rust comparé à Axum</caption>
  <thead><tr><th scope="col">Temps Laravel Rust / Axum</th><th scope="col">Rapport</th></tr></thead><tbody>
  <tr><th scope="row">Bench 1 : petite API</th><td><div class="cell"><span class="num">3,0 fois</span><span class="track" aria-hidden="true"><span class="bar lara" style="width:100%"></span></span></div></td></tr>
  <tr><th scope="row">Bench 2 : blog complet</th><td><div class="cell"><span class="num best">1,5 fois</span><span class="track" aria-hidden="true"><span class="bar lara" style="width:50%"></span></span></div></td></tr>
  </tbody></table>

  <footer><span>Coût réel : tokens consommés par chaque agent, au tarif Claude Opus 5.5.</span><span>1 / 2</span></footer>
</section>

<section class="page" aria-label="Page 2">
  <h2 style="margin-top:0">Performances</h2>
  {perf_table}
  <p class="note">Laravel Rust gagne sur l'API, mais crée une session à chaque visite HTML (bug signalé).</p>

  <h2>Compilation et ressources</h2>
  {build_table}

  <h2>Points forts et faibles</h2>
  <div class="pcs">{pros_html}</div>
  <p class="legend"><i style="background:#15803D;border-radius:50%"></i>Point fort <i style="background:#B91C1C"></i>Point faible</p>

  <h2>Idéal pour</h2>
  <div class="verdict">{verdict_html}</div>

  <footer><span>Limites : un agent par techno, bruit de mesure d'environ 5 %, tout sur la même machine.</span><span>2 / 2</span></footer>
</section>
</body></html>"""

for bad in ["—", "–", "→", "≈", "·", "×"]:
    assert bad not in html, f"forbidden character {bad!r} in output"
Path(__file__).with_name("benchmark.html").write_text(html, encoding="utf-8")
print("ok")
