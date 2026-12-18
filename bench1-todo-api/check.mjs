// Conformance test for SPEC.md; usage: node check.mjs <port>
const port = process.argv[2];
if (!port) { console.error('usage: node check.mjs <port>'); process.exit(2); }
const base = `http://127.0.0.1:${port}`;
let pass = 0, fail = 0;

async function req(method, path, body, raw) {
  const opts = { method, headers: {} };
  if (body !== undefined) {
    opts.headers['content-type'] = 'application/json';
    opts.headers['accept'] = 'application/json';
    opts.body = raw ? body : JSON.stringify(body);
  } else opts.headers['accept'] = 'application/json';
  const r = await fetch(base + path, opts);
  const text = await r.text();
  let json; try { json = JSON.parse(text); } catch { json = undefined; }
  return { status: r.status, text, json, type: r.headers.get('content-type') || '' };
}

function check(name, cond, detail) {
  if (cond) { pass++; } else { fail++; console.log(`FAIL ${name}${detail ? ' -> ' + detail : ''}`); }
}

const isTodo = t => t && Number.isInteger(t.id) && typeof t.title === 'string' && typeof t.completed === 'boolean' && typeof t.created_at === 'string';
const has422 = r => r.status === 422 && r.json && typeof r.json.errors === 'object' && r.json.errors !== null;

let r = await req('GET', '/api/hello');
check('hello', r.status === 200 && r.text === 'Hello World', `${r.status} ${r.text}`);

r = await req('POST', '/api/todos', { title: 'first' });
check('create 201', r.status === 201 && isTodo(r.json) && r.json.title === 'first' && r.json.completed === false, `${r.status} ${r.text}`);
check('create json content-type', r.type.includes('application/json'), r.type);
const id = r.json?.id;

r = await req('POST', '/api/todos', { title: 'second', completed: true });
check('create completed', r.status === 201 && r.json?.completed === true, r.text);
const id2 = r.json?.id;

for (const [name, body, raw] of [
  ['missing title', {}],
  ['empty title', { title: '   ' }],
  ['long title', { title: 'x'.repeat(201) }],
  ['title not string', { title: 42 }],
  ['completed not bool', { title: 'ok', completed: 'yes' }],
  ['invalid json', '{not json', true],
]) {
  r = await req('POST', '/api/todos', body, raw);
  check(`create 422 ${name}`, has422(r), `${r.status} ${r.text}`);
}

r = await req('GET', `/api/todos/${id}`);
check('show', r.status === 200 && isTodo(r.json) && r.json.id === id, `${r.status} ${r.text}`);
r = await req('GET', '/api/todos/999999999');
check('show 404', r.status === 404, `${r.status}`);

r = await req('PUT', `/api/todos/${id}`, { completed: true });
check('update partial completed', r.status === 200 && r.json?.completed === true && r.json?.title === 'first', `${r.status} ${r.text}`);
r = await req('PUT', `/api/todos/${id}`, { title: 'renamed' });
check('update partial title', r.status === 200 && r.json?.title === 'renamed' && r.json?.completed === true, `${r.status} ${r.text}`);
r = await req('PUT', `/api/todos/${id}`, { title: '' });
check('update 422', has422(r), `${r.status} ${r.text}`);
r = await req('PUT', '/api/todos/999999999', { title: 'x' });
check('update 404', r.status === 404, `${r.status}`);

r = await req('GET', '/api/todos?limit=100');
check('index', r.status === 200 && Array.isArray(r.json) && r.json.every(isTodo), `${r.status} ${r.text.slice(0, 200)}`);
const ids = (r.json || []).map(t => t.id);
check('index sorted asc', ids.every((v, i) => i === 0 || ids[i - 1] < v));
check('index contains created', ids.includes(id) && ids.includes(id2));
r = await req('GET', '/api/todos');
check('index default limit <= 20', Array.isArray(r.json) && r.json.length <= 20);
r = await req('GET', '/api/todos?limit=1&offset=1');
check('index limit/offset', Array.isArray(r.json) && r.json.length === 1 && r.json[0].id === ids[1], r.text);
for (const q of ['limit=0', 'limit=101', 'limit=abc', 'offset=-1']) {
  r = await req('GET', `/api/todos?${q}`);
  check(`index 422 ${q}`, has422(r), `${r.status} ${r.text}`);
}

r = await req('DELETE', `/api/todos/${id}`);
check('delete 204', r.status === 204 && r.text === '', `${r.status} ${r.text}`);
r = await req('DELETE', `/api/todos/${id}`);
check('delete 404', r.status === 404, `${r.status}`);
r = await req('GET', `/api/todos/${id}`);
check('deleted gone', r.status === 404, `${r.status}`);
await req('DELETE', `/api/todos/${id2}`);

r = await req('GET', '/api/compute?n=20');
check('compute', r.status === 200 && r.json?.n === 20 && r.json?.result === 6765, r.text);
r = await req('GET', '/api/compute?n=0');
check('compute 0', r.json?.result === 0, r.text);
for (const q of ['', '?n=36', '?n=-1', '?n=abc']) {
  r = await req('GET', `/api/compute${q}`);
  check(`compute 422 '${q}'`, has422(r), `${r.status} ${r.text}`);
}

r = await req('GET', '/api/json');
const j = r.json;
check('json', r.status === 200 && Array.isArray(j) && j.length === 100
  && j[0].id === 1 && j[0].name === 'item-1' && j[0].value === 1.5 && JSON.stringify(j[0].tags) === '["a","b","c"]'
  && j[99].id === 100 && j[99].value === 150, r.text.slice(0, 200));

console.log(`\n${pass} passed, ${fail} failed`);
process.exit(fail ? 1 : 0);
