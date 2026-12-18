// Empties the 3 bench databases so each runtime bench starts from zero rows.
import { DatabaseSync } from 'node:sqlite';
import { rmSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = dirname(fileURLToPath(import.meta.url));
for (const f of ['rust-pur/todos.db', 'axum/database.sqlite']) for (const s of ['', '-wal', '-shm']) rmSync(join(ROOT, f + s), { force: true });
const d = new DatabaseSync(join(ROOT, 'laravel-rust/storage/app/database.sqlite'));
d.exec("DELETE FROM todos; DELETE FROM sqlite_sequence WHERE name = 'todos';");
console.log('databases reset');
