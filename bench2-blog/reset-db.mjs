// Empties the 3 bench2 databases before a run (Laravel Rust schema is recreated by its own migrate:fresh).
import { rmSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = dirname(fileURLToPath(import.meta.url));
const EXE = process.platform === 'win32' ? '.exe' : '';

for (const f of ['rust-pur/app.db', 'axum/database.sqlite'])
  for (const s of ['', '-wal', '-shm']) rmSync(join(ROOT, f + s), { force: true });

const laravel = join(ROOT, 'laravel-rust');
const r = spawnSync(join(laravel, 'target', 'release', `laravel-rust${EXE}`), ['migrate:fresh', '-n'], { cwd: laravel, stdio: 'ignore' });
if (r.status !== 0) { console.error('laravel-rust migrate:fresh failed: build it with cargo build --release first'); process.exit(1); }
console.log('bench2 databases reset');
