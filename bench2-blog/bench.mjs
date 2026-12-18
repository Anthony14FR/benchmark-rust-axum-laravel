// Bench2 runner: compile + runtime (via each project's run.json) sequentially; usage: node bench.mjs [compile|runtime|all]
import { spawn, spawnSync } from 'node:child_process';
import { statSync, writeFileSync, readFileSync, existsSync, utimesSync } from 'node:fs';
import { dirname, join, isAbsolute } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = dirname(fileURLToPath(import.meta.url));
const EXE = process.platform === 'win32' ? '.exe' : '';
const PROJECTS = [
  { name: 'rust-pur', bin: `rust-pur${EXE}`, port: 9001, touch: 'src/main.rs' },
  { name: 'axum', bin: `axum-app${EXE}`, port: 9002, touch: 'src/main.rs' },
  { name: 'laravel-rust', bin: `laravel-rust${EXE}`, port: 9000, touch: 'src/http/handlers/posts.rs' },
];
const mode = process.argv[2] || 'all';
const REPS = 3, DURATION = '10s', WARMUP = '3s', CONC = 64;
const resultsPath = join(ROOT, 'results.json');
const results = existsSync(resultsPath) ? JSON.parse(readFileSync(resultsPath, 'utf8')) : {};
const log = (...a) => console.log(new Date().toISOString().slice(11, 19), ...a);
const sleep = ms => new Promise(r => setTimeout(r, ms));
let seedErrors = {};
const save = () => writeFileSync(resultsPath, JSON.stringify(results, null, 2));

function timed(args, cwd) {
  const t = performance.now();
  const r = spawnSync('cargo', args, { cwd, stdio: ['ignore', 'ignore', 'pipe'], encoding: 'utf8' });
  if (r.status !== 0) throw new Error(`cargo ${args.join(' ')} failed in ${cwd}:\n${r.stderr.slice(-2000)}`);
  return +((performance.now() - t) / 1000).toFixed(2);
}
// Touch a handler, not main.rs: Laravel Rust keeps the app in a lib crate that main.rs changes do not rebuild.
const touchSource = (cwd, file) => { const n = new Date(); utimesSync(join(cwd, file), n, n); };

function compile(p) {
  const cwd = join(ROOT, p.name);
  log(`[${p.name}] cargo clean`);
  spawnSync('cargo', ['clean'], { cwd, stdio: 'ignore' });
  const r = {};
  r.cold_debug_s = timed(['build'], cwd);
  r.cold_release_s = timed(['build', '--release'], cwd);
  touchSource(cwd, p.touch); r.incr_debug_s = timed(['build'], cwd);
  touchSource(cwd, p.touch); r.incr_release_s = timed(['build', '--release'], cwd);
  r.binary_mb = +(statSync(join(cwd, 'target', 'release', p.bin)).size / 1048576).toFixed(2);
  log(`[${p.name}]`, r);
  return r;
}

// Windows only: summed working set via PowerShell, locale independent.
function rssMb(pids) {
  const r = spawnSync('powershell', ['-NoProfile', '-c', `(Get-Process -Id ${pids.join(',')} | Measure-Object WorkingSet64 -Sum).Sum`], { encoding: 'utf8' });
  const n = parseInt(r.stdout.trim(), 10);
  return Number.isFinite(n) ? +(n / 1048576).toFixed(1) : null;
}

// Minimal API client with cookie jar + bearer token, same contract as check.mjs.
class Client {
  constructor(base) { this.base = base; this.jar = new Map(); this.token = null; }
  headers() {
    const h = { accept: 'application/json', 'content-type': 'application/json' };
    if (this.jar.size) h.cookie = [...this.jar].map(([k, v]) => `${k}=${v}`).join('; ');
    if (this.token) h.authorization = `Bearer ${this.token}`;
    return h;
  }
  async req(method, path, body) {
    // Seeding retries 5xx (e.g. SQLite busy) and counts them so robustness shows up in the results.
    for (let attempt = 0; ; attempt++) {
      try { return await this.once(method, path, body); }
      catch (e) { if (!e.retryable || attempt >= 5) throw e; seedErrors[e.status] = (seedErrors[e.status] || 0) + 1; await sleep(50 * (attempt + 1)); }
    }
  }
  async once(method, path, body) {
    const r = await fetch(this.base + path, { method, headers: this.headers(), body: body === undefined ? undefined : JSON.stringify(body) });
    for (const c of r.headers.getSetCookie()) { const pair = c.split(';')[0]; const i = pair.indexOf('='); this.jar.set(pair.slice(0, i).trim(), pair.slice(i + 1).trim()); }
    const text = await r.text();
    let json; try { json = JSON.parse(text); } catch {}
    if (json?.token) this.token = json.token;
    if (r.status >= 400) throw Object.assign(new Error(`${method} ${path} -> ${r.status} ${text.slice(0, 200)}`), { status: r.status, retryable: r.status >= 500 });
    return json;
  }
}

async function pool(items, n, fn) {
  const out = []; let i = 0;
  await Promise.all(Array.from({ length: n }, async () => { while (i < items.length) { const k = i++; out[k] = await fn(items[k], k); } }));
  return out;
}

async function waitUp(port) {
  for (let i = 0; i < 150; i++) { try { if ((await fetch(`http://127.0.0.1:${port}/api/hello`)).ok) return; } catch {} await sleep(200); }
  throw new Error(`server on ${port} did not start`);
}

async function seed(base) {
  const words = 'lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor'.split(' ');
  const users = await pool(Array.from({ length: 20 }, (_, i) => i), 10, async i => {
    const c = new Client(base);
    await c.req('POST', '/api/register', { name: `User ${i}`, email: `seed${i}@example.com`, password: 'seed-password' });
    return c;
  });
  const jobs = [];
  for (let u = 0; u < 20; u++) for (let k = 0; k < 15; k++) jobs.push([u, k]);
  const slugs = await pool(jobs, 20, async ([u, k]) => {
    const body = Array.from({ length: 150 }, (_, i) => words[(i + k) % words.length]).join(' ');
    const p = await users[u].req('POST', '/api/posts', { title: `Seed post ${u}-${k} about things`, body, status: 'published', tags: [`tag${k % 15}`, `tag${(k + 3) % 15}`, `tag${(k + 7) % 15}`] });
    return p.slug;
  });
  await pool(Array.from({ length: 1500 }, (_, i) => i), 20, i => users[(i * 7) % 20].req('POST', `/api/posts/${slugs[i % slugs.length]}/comments`, { body: `Comment number ${i}` }));
  return { users, slugs };
}

function oha(args) {
  const r = spawnSync('oha', ['--no-tui', '--output-format', 'json', '-c', String(CONC), ...args], { encoding: 'utf8', maxBuffer: 1 << 26 });
  if (r.status !== 0) throw new Error(`oha failed: ${r.stderr}`);
  return JSON.parse(r.stdout);
}
const median = a => [...a].sort((x, y) => x - y)[Math.floor(a.length / 2)];

async function runtime(p) {
  const cwd = join(ROOT, p.name);
  const cfg = JSON.parse(readFileSync(join(cwd, 'run.json'), 'utf8'));
  const resolve = c => (isAbsolute(c) || !c.includes('/') && !c.includes('\\')) ? c : join(cwd, c);
  for (const [cmd, ...args] of cfg.setup || []) spawnSync(resolve(cmd), args, { cwd, stdio: 'ignore' });
  const procs = (cfg.processes || []).map(([cmd, ...args]) => spawn(resolve(cmd), args, { cwd, stdio: 'ignore' }));
  const base = `http://127.0.0.1:${p.port}`;
  try {
    await waitUp(p.port);
    await sleep(1000);
    const r = { processes: procs.length, idle_rss_mb: rssMb(procs.map(x => x.pid)) };
    seedErrors = {};
    const t0 = performance.now();
    const { users, slugs } = await seed(base);
    r.seed_errors_retried = seedErrors;
    r.seed_s = +((performance.now() - t0) / 1000).toFixed(1);
    const me = users[0];
    const auth = me.token ? ['-H', `authorization: Bearer ${me.token}`] : ['-H', `cookie: ${[...me.jar].map(([k, v]) => `${k}=${v}`).join('; ')}`];
    const apiUrls = join(ROOT, `.urls-api-${p.name}.txt`), htmlUrls = join(ROOT, `.urls-html-${p.name}.txt`);
    writeFileSync(apiUrls, slugs.map(s => `${base}/api/posts/${s}`).join('\n'));
    writeFileSync(htmlUrls, slugs.map(s => `${base}/posts/${s}`).join('\n'));
    const json = ['-H', 'accept: application/json'];
    const scenarios = {
      api_posts_list: [...json, `${base}/api/posts?page=2&per_page=10`],
      api_post_show: [...json, '--urls-from-file', apiUrls],
      api_tags: [...json, `${base}/api/tags`],
      html_home: ['-H', 'accept: text/html', `${base}/`],
      html_post: ['-H', 'accept: text/html', '--urls-from-file', htmlUrls],
      api_me_auth: [...json, ...auth, `${base}/api/me`],
      api_comment_create: [...json, ...auth, '-m', 'POST', '-T', 'application/json', '-d', '{"body":"bench comment"}', `${base}/api/posts/${slugs[0]}/comments`],
    };
    r.scenarios = {};
    for (const [name, args] of Object.entries(scenarios)) {
      oha(['-z', WARMUP, ...args]);
      const runs = [];
      for (let i = 0; i < REPS; i++) {
        const o = oha(['-z', DURATION, ...args]);
        runs.push({ rps: +o.summary.requestsPerSec.toFixed(0), avg_ms: +(o.summary.average * 1000).toFixed(3), p99_ms: +(o.latencyPercentiles.p99 * 1000).toFixed(3), codes: o.statusCodeDistribution });
      }
      const best = runs.find(x => x.rps === median(runs.map(y => y.rps)));
      r.scenarios[name] = { ...best, runs: runs.map(x => x.rps) };
      log(`[${p.name}] ${name}: ${best.rps} req/s, avg ${best.avg_ms} ms, p99 ${best.p99_ms} ms`, JSON.stringify(best.codes));
    }
    r.loaded_rss_mb = rssMb(procs.map(x => x.pid));
    log(`[${p.name}] rss idle ${r.idle_rss_mb} MB, loaded ${r.loaded_rss_mb} MB, seed ${r.seed_s}s`);
    return r;
  } finally {
    for (const x of procs) x.kill();
    await sleep(1000);
  }
}

for (const p of PROJECTS) {
  results[p.name] ??= {};
  if (mode === 'compile' || mode === 'all') { results[p.name].compile = compile(p); save(); }
}
for (const p of PROJECTS) {
  if (mode === 'runtime' || mode === 'all') { results[p.name].runtime = await runtime(p); save(); }
}
log('done ->', resultsPath);
