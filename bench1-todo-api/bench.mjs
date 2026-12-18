// Runs compile + runtime benchmarks sequentially for the 3 projects; usage: node bench.mjs [compile|runtime|all]
import { spawn, spawnSync } from 'node:child_process';
import { statSync, writeFileSync, readFileSync, existsSync, utimesSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = dirname(fileURLToPath(import.meta.url));
const EXE = process.platform === 'win32' ? '.exe' : '';
const PROJECTS = [
  { name: 'rust-pur', dir: 'rust-pur', bin: `rust-pur${EXE}`, port: 8001, args: [], touch: 'src/main.rs' },
  { name: 'axum', dir: 'axum', bin: `axum-app${EXE}`, port: 8002, args: [], touch: 'src/main.rs' },
  { name: 'laravel-rust', dir: 'laravel-rust', bin: `laravel-rust${EXE}`, port: 8000, args: ['serve'], migrate: true, touch: 'src/http/handlers/todos.rs' },
];
const mode = process.argv[2] || 'all';
const REPS = 3, DURATION = '10s', WARMUP = '3s', CONC = 64;
const resultsPath = join(ROOT, 'results.json');
const results = existsSync(resultsPath) ? JSON.parse(readFileSync(resultsPath, 'utf8')) : {};

const log = (...a) => console.log(new Date().toISOString().slice(11, 19), ...a);
const sleep = ms => new Promise(r => setTimeout(r, ms));
const save = () => writeFileSync(resultsPath, JSON.stringify(results, null, 2));

function timed(cmd, args, cwd) {
  const t = performance.now();
  const r = spawnSync(cmd, args, { cwd, stdio: ['ignore', 'ignore', 'pipe'], encoding: 'utf8', shell: false });
  const s = (performance.now() - t) / 1000;
  if (r.status !== 0) throw new Error(`${cmd} ${args.join(' ')} failed in ${cwd}:\n${r.stderr.slice(-2000)}`);
  return +s.toFixed(2);
}

// Touch a handler, not main.rs: Laravel Rust keeps the app in a lib crate that main.rs changes do not rebuild.
function touchSource(cwd, file) {
  const now = new Date();
  utimesSync(join(cwd, file), now, now);
}

function compile(p) {
  const cwd = join(ROOT, p.dir);
  log(`[${p.name}] cargo clean`);
  spawnSync('cargo', ['clean'], { cwd, stdio: 'ignore' });
  const r = {};
  log(`[${p.name}] cold debug`);
  r.cold_debug_s = timed('cargo', ['build'], cwd);
  log(`[${p.name}] cold release`);
  r.cold_release_s = timed('cargo', ['build', '--release'], cwd);
  touchSource(cwd, p.touch);
  r.incr_debug_s = timed('cargo', ['build'], cwd);
  touchSource(cwd, p.touch);
  r.incr_release_s = timed('cargo', ['build', '--release'], cwd);
  r.binary_mb = +(statSync(join(cwd, 'target', 'release', p.bin)).size / 1048576).toFixed(2);
  log(`[${p.name}]`, r);
  return r;
}

// Windows only: working set via PowerShell, locale independent.
function rssMb(pid) {
  const r = spawnSync('powershell', ['-NoProfile', '-c', `(Get-Process -Id ${pid}).WorkingSet64`], { encoding: 'utf8' });
  const n = parseInt(r.stdout.trim(), 10);
  return Number.isFinite(n) ? +(n / 1048576).toFixed(1) : null;
}

async function waitUp(port) {
  for (let i = 0; i < 100; i++) {
    try { if ((await fetch(`http://127.0.0.1:${port}/api/hello`)).ok) return; } catch {}
    await sleep(200);
  }
  throw new Error(`server on ${port} did not start`);
}

async function seed(port, n) {
  const ids = [];
  for (let i = 0; i < n; i += 50) {
    const batch = Array.from({ length: Math.min(50, n - i) }, (_, k) =>
      fetch(`http://127.0.0.1:${port}/api/todos`, { method: 'POST', headers: { 'content-type': 'application/json', accept: 'application/json' }, body: JSON.stringify({ title: `seed ${i + k}` }) }).then(r => r.json()));
    for (const t of await Promise.all(batch)) ids.push(t.id);
  }
  return ids;
}

function oha(args) {
  const r = spawnSync('oha', ['--no-tui', '--output-format', 'json', '-c', String(CONC), ...args], { encoding: 'utf8', maxBuffer: 1 << 26 });
  if (r.status !== 0) throw new Error(`oha failed: ${r.stderr}`);
  return JSON.parse(r.stdout);
}

const median = a => [...a].sort((x, y) => x - y)[Math.floor(a.length / 2)];

async function runtime(p) {
  const cwd = join(ROOT, p.dir);
  const exe = join(cwd, 'target', 'release', p.bin);
  if (p.migrate) spawnSync(exe, ['migrate', '-n'], { cwd, stdio: 'ignore' });
  const proc = spawn(exe, p.args, { cwd, stdio: 'ignore' });
  try {
    await waitUp(p.port);
    await sleep(500);
    const r = { idle_rss_mb: rssMb(proc.pid) };
    const ids = await seed(p.port, 1000);
    const lo = Math.min(...ids), hi = Math.max(...ids);
    const base = `http://127.0.0.1:${p.port}`;
    const json = ['-H', 'accept: application/json'];
    const idsFile = join(ROOT, `.ids-${p.name}.txt`);
    writeFileSync(idsFile, ids.slice(0, 1000).map(id => `${base}/api/todos/${id}`).join('\n'));
    const scenarios = {
      hello: [`${base}/api/hello`],
      json: [...json, `${base}/api/json`],
      compute_n25: [...json, `${base}/api/compute?n=25`],
      todos_list: [...json, `${base}/api/todos?limit=20&offset=100`],
      todos_show: [...json, '--urls-from-file', idsFile],
      todos_create: [...json, '-m', 'POST', '-T', 'application/json', '-d', '{"title":"bench item","completed":false}', `${base}/api/todos`],
    };
    r.scenarios = {};
    for (const [name, args] of Object.entries(scenarios)) {
      oha(['-z', WARMUP, ...args]);
      const runs = [];
      for (let i = 0; i < REPS; i++) {
        const o = oha(['-z', DURATION, ...args]);
        runs.push({
          rps: +o.summary.requestsPerSec.toFixed(0),
          avg_ms: +(o.summary.average * 1000).toFixed(3),
          p99_ms: +(o.latencyPercentiles.p99 * 1000).toFixed(3),
          success: o.summary.successRate,
          codes: o.statusCodeDistribution,
        });
      }
      const best = runs.find(x => x.rps === median(runs.map(y => y.rps)));
      r.scenarios[name] = { ...best, runs: runs.map(x => x.rps) };
      log(`[${p.name}] ${name}: ${best.rps} req/s, p99 ${best.p99_ms} ms`, JSON.stringify(best.codes));
    }
    r.loaded_rss_mb = rssMb(proc.pid);
    log(`[${p.name}] rss idle ${r.idle_rss_mb} MB, after load ${r.loaded_rss_mb} MB`);
    return r;
  } finally {
    proc.kill();
    await sleep(500);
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
