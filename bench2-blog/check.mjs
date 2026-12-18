// Conformance test for SPEC.md against a running server; usage: node check.mjs <port>
const port = process.argv[2];
if (!port) { console.error('usage: node check.mjs <port>'); process.exit(2); }
const base = `http://127.0.0.1:${port}`;
const run = Date.now().toString(36);
let pass = 0, fail = 0;

function check(name, cond, detail) {
  if (cond) pass++; else { fail++; console.log(`FAIL ${name}${detail ? ' -> ' + detail : ''}`); }
}

// HTTP client with a cookie jar and optional bearer token, like a browser or API consumer.
class Client {
  constructor() { this.jar = new Map(); this.token = null; }
  async req(method, path, body, { raw = false, accept = 'application/json' } = {}) {
    const headers = { accept };
    if (this.jar.size) headers.cookie = [...this.jar].map(([k, v]) => `${k}=${v}`).join('; ');
    if (this.token) headers.authorization = `Bearer ${this.token}`;
    const opts = { method, headers, redirect: 'manual' };
    if (body !== undefined) { headers['content-type'] = 'application/json'; opts.body = raw ? body : JSON.stringify(body); }
    const r = await fetch(base + path, opts);
    for (const c of r.headers.getSetCookie()) {
      const [pair, ...attrs] = c.split(';');
      const i = pair.indexOf('=');
      const k = pair.slice(0, i).trim(), v = pair.slice(i + 1).trim();
      const expired = attrs.some(a => /max-age=\s*0\b/i.test(a) || (/expires=/i.test(a) && Date.parse(a.split('=')[1]) < Date.now()));
      if (expired || v === '') this.jar.delete(k); else this.jar.set(k, v);
    }
    const text = await r.text();
    let json; try { json = JSON.parse(text); } catch { json = undefined; }
    return { status: r.status, text, json, type: r.headers.get('content-type') || '' };
  }
  async auth(path, body) {
    const r = await this.req('POST', path, body);
    if (r.json?.token) this.token = r.json.token;
    return r;
  }
}

const has422 = r => r.status === 422 && r.json && typeof r.json.errors === 'object' && r.json.errors !== null;
const isUser = u => u && Number.isInteger(u.id) && typeof u.name === 'string' && typeof u.email === 'string' && !('password' in u);
const isPost = p => p && Number.isInteger(p.id) && typeof p.title === 'string' && typeof p.slug === 'string' && typeof p.body === 'string'
  && ['draft', 'published'].includes(p.status) && p.author && Number.isInteger(p.author.id) && typeof p.author.name === 'string'
  && Array.isArray(p.tags) && Number.isInteger(p.comments_count) && (p.word_count === null || Number.isInteger(p.word_count))
  && (p.published_at === null || typeof p.published_at === 'string') && typeof p.created_at === 'string' && typeof p.updated_at === 'string';
const isComment = c => c && Number.isInteger(c.id) && typeof c.body === 'string' && c.author && Number.isInteger(c.author.id) && typeof c.created_at === 'string';
const sleep = ms => new Promise(r => setTimeout(r, ms));
async function poll(fn, ms = 10000) { const end = Date.now() + ms; let v; while (Date.now() < end) { v = await fn(); if (v.ok) return v; await sleep(250); } return v; }

const anon = new Client(), alice = new Client(), bob = new Client();
let r = await anon.req('GET', '/api/hello');
check('hello', r.status === 200 && r.text === 'Hello World', `${r.status} ${r.text}`);

// --- auth
const aliceEmail = `alice-${run}@example.com`, bobEmail = `bob-${run}@example.com`;
r = await alice.auth('/api/register', { name: 'Alice', email: aliceEmail, password: 'secret-pass-1' });
check('register 201', r.status === 201 && isUser(r.json) && r.json.email === aliceEmail, `${r.status} ${r.text}`);
const aliceId = r.json?.id;
r = await alice.req('GET', '/api/me');
check('me after register', r.status === 200 && r.json?.id === aliceId, `${r.status} ${r.text}`);
r = await bob.auth('/api/register', { name: 'Bob', email: bobEmail, password: 'secret-pass-2' });
check('register bob', r.status === 201, `${r.status} ${r.text}`);
const bobId = r.json?.id;

for (const [n, b] of [['missing name', { email: `x-${run}@example.com`, password: 'longenough' }],
  ['bad email', { name: 'X', email: 'not-an-email', password: 'longenough' }],
  ['short password', { name: 'X', email: `y-${run}@example.com`, password: 'short' }],
  ['duplicate email (case)', { name: 'X', email: aliceEmail.toUpperCase(), password: 'longenough' }],
  ['long name', { name: 'n'.repeat(101), email: `z-${run}@example.com`, password: 'longenough' }]]) {
  r = await new Client().req('POST', '/api/register', b);
  check(`register 422 ${n}`, has422(r), `${r.status} ${r.text}`);
}

r = await anon.req('GET', '/api/me');
check('me anon 401', r.status === 401, `${r.status}`);
r = await new Client().req('POST', '/api/login', { email: aliceEmail, password: 'wrong-password' });
check('login wrong 422', has422(r) && 'email' in r.json.errors, `${r.status} ${r.text}`);
const carol = new Client();
r = await carol.auth('/api/login', { email: aliceEmail, password: 'secret-pass-1' });
check('login 200', r.status === 200 && isUser(r.json) && r.json.id === aliceId, `${r.status} ${r.text}`);
r = await carol.req('POST', '/api/logout');
check('logout 204', r.status === 204, `${r.status} ${r.text}`);
r = await carol.req('GET', '/api/me');
check('me after logout 401', r.status === 401, `${r.status}`);

// --- posts
r = await anon.req('POST', '/api/posts', { title: 'x', body: 'y' });
check('create anon 401', r.status === 401, `${r.status}`);
r = await alice.req('POST', '/api/posts', { title: `Hello World ${run}!`, body: 'one two  three\nfour', status: 'published', tags: [' Rust ', 'web', 'rust'] });
check('create published 201', r.status === 201 && isPost(r.json), `${r.status} ${r.text}`);
const p1 = r.json || {};
const slug1 = `hello-world-${run}`;
check('slug format', p1.slug === slug1, p1.slug);
check('tags normalized + dedup + sorted', JSON.stringify(p1.tags) === '["rust","web"]', JSON.stringify(p1.tags));
check('published_at set', typeof p1.published_at === 'string');
check('author', p1.author?.id === aliceId && p1.author?.name === 'Alice');
r = await alice.req('POST', '/api/posts', { title: `Hello World ${run}!`, body: 'dup' });
check('slug dedupe -2', r.status === 201 && r.json?.slug === `${slug1}-2` && r.json?.status === 'draft' && r.json?.published_at === null, `${r.status} ${r.json?.slug}`);
const draftSlug = r.json?.slug;
r = await alice.req('POST', '/api/posts', { title: '!!!', body: 'symbols' });
check('slug fallback post', r.status === 201 && /^post(-\d+)?$/.test(r.json?.slug || ''), r.json?.slug);
const symSlug = r.json?.slug;

for (const [n, b] of [['empty title', { title: '  ', body: 'b' }], ['long title', { title: 't'.repeat(201), body: 'b' }],
  ['missing body', { title: 't' }], ['bad status', { title: 't', body: 'b', status: 'archived' }],
  ['tags not array', { title: 't', body: 'b', tags: 'rust' }], ['too many tags', { title: 't', body: 'b', tags: Array.from({ length: 11 }, (_, i) => `t${i}`) }],
  ['long tag', { title: 't', body: 'b', tags: ['x'.repeat(31)] }], ['invalid json', '{oops', true]]) {
  r = await alice.req('POST', '/api/posts', b, { raw: n === 'invalid json' });
  check(`create 422 ${n}`, has422(r), `${r.status} ${r.text}`);
}

r = await poll(async () => { const x = await anon.req('GET', `/api/posts/${slug1}`); return { ok: x.json?.word_count === 4, x }; });
check('job word_count = 4', r.ok, r.x?.text);
r = await anon.req('GET', `/api/posts/${draftSlug}`);
check('draft hidden from anon', r.status === 404, `${r.status}`);
r = await bob.req('GET', `/api/posts/${draftSlug}`);
check('draft hidden from other user', r.status === 404, `${r.status}`);
r = await alice.req('GET', `/api/posts/${draftSlug}`);
check('draft visible to author', r.status === 200 && r.json?.status === 'draft', `${r.status}`);
r = await anon.req('GET', '/api/posts/does-not-exist');
check('show 404', r.status === 404, `${r.status}`);

r = await bob.req('PUT', `/api/posts/${slug1}`, { title: 'hacked' });
check('update other 403', r.status === 403, `${r.status}`);
r = await anon.req('PUT', `/api/posts/${slug1}`, { title: 'hacked' });
check('update anon 401', r.status === 401, `${r.status}`);
r = await alice.req('PUT', `/api/posts/${slug1}`, { title: '' });
check('update 422', has422(r), `${r.status} ${r.text}`);
r = await alice.req('PUT', `/api/posts/${slug1}`, { title: 'Renamed', tags: ['Go'] });
check('update partial', r.status === 200 && r.json?.title === 'Renamed' && r.json?.slug === slug1 && JSON.stringify(r.json?.tags) === '["go"]' && r.json?.body === 'one two  three\nfour', `${r.status} ${r.text}`);
const pub1 = r.json?.published_at;
r = await alice.req('PUT', `/api/posts/${slug1}`, { body: 'a b c d e f' });
check('published_at unchanged', r.json?.published_at === pub1);
r = await poll(async () => { const x = await anon.req('GET', `/api/posts/${slug1}`); return { ok: x.json?.word_count === 6, x }; });
check('job reruns on body change', r.ok, r.x?.text);
r = await alice.req('PUT', `/api/posts/${draftSlug}`, { status: 'published', body: 'w1 w2 w3' });
check('publish draft', r.status === 200 && r.json?.status === 'published' && typeof r.json?.published_at === 'string', `${r.status} ${r.text}`);
r = await poll(async () => { const x = await anon.req('GET', `/api/posts/${draftSlug}`); return { ok: x.json?.word_count === 3, x }; });
check('job on publish', r.ok, r.x?.text);
r = await anon.req('PUT', '/api/posts/nope', { title: 'x' });
check('update missing 404 or 401', r.status === 404 || r.status === 401, `${r.status}`);
r = await alice.req('PUT', '/api/posts/nope', { title: 'x' });
check('update missing 404', r.status === 404, `${r.status}`);

// --- comments
r = await anon.req('POST', `/api/posts/${slug1}/comments`, { body: 'hi' });
check('comment anon 401', r.status === 401, `${r.status}`);
r = await bob.req('POST', `/api/posts/${slug1}/comments`, { body: '  first <b>!</b>  ' });
check('comment 201', r.status === 201 && isComment(r.json) && r.json.author.id === bobId && r.json.body === 'first <b>!</b>', `${r.status} ${r.text}`);
const c1 = r.json?.id;
r = await alice.req('POST', `/api/posts/${slug1}/comments`, { body: 'second' });
const c2 = r.json?.id;
r = await bob.req('POST', `/api/posts/${slug1}/comments`, { body: '   ' });
check('comment 422 empty', has422(r), `${r.status} ${r.text}`);
r = await bob.req('POST', `/api/posts/${slug1}/comments`, { body: 'x'.repeat(1001) });
check('comment 422 long', has422(r), `${r.status}`);
r = await bob.req('POST', `/api/posts/${symSlug}/comments`, { body: 'on draft' });
check('comment on draft 404', r.status === 404, `${r.status}`);
r = await anon.req('GET', `/api/posts/${slug1}/comments`);
check('comments list', r.status === 200 && Array.isArray(r.json) && r.json.length === 2 && r.json.every(isComment) && r.json[0].id === c1 && r.json[1].id === c2, `${r.status} ${r.text}`);
r = await anon.req('GET', `/api/posts/${slug1}`);
check('comments_count', r.json?.comments_count === 2, r.json?.comments_count);
r = await alice.req('POST', '/api/posts', { title: `Bob target ${run}`, body: 'x', status: 'published' });
const bobPostSlug = r.json?.slug;
r = await bob.req('POST', `/api/posts/${bobPostSlug}/comments`, { body: 'bob comment' });
const c3 = r.json?.id;
const eve = new Client();
await eve.auth('/api/register', { name: 'Eve', email: `eve-${run}@example.com`, password: 'secret-pass-3' });
r = await eve.req('DELETE', `/api/comments/${c3}`);
check('delete comment other 403', r.status === 403, `${r.status}`);
r = await anon.req('DELETE', `/api/comments/${c3}`);
check('delete comment anon 401', r.status === 401, `${r.status}`);
r = await alice.req('DELETE', `/api/comments/${c3}`);
check('delete comment by post author 204', r.status === 204, `${r.status}`);
r = await bob.req('DELETE', `/api/comments/${c1}`);
check('delete comment by comment author 204', r.status === 204, `${r.status}`);
r = await bob.req('DELETE', `/api/comments/${c1}`);
check('delete comment 404', r.status === 404, `${r.status}`);

// --- listing, pagination, filters, tags
const tagName = `tag-${run}`;
const created = [];
for (let i = 0; i < 12; i++) {
  r = await bob.req('POST', '/api/posts', { title: `Bob post ${i} ${run}`, body: `body ${i}`, status: 'published', tags: [tagName, i % 2 ? 'odd' : 'even'] });
  created.push(r.json?.slug);
  await sleep(5);
}
await bob.req('POST', '/api/posts', { title: `Bob draft ${run}`, body: 'hidden', tags: [tagName] });
r = await anon.req('GET', `/api/posts?tag=${tagName}&per_page=5`);
check('list filter tag', r.status === 200 && Array.isArray(r.json?.data) && r.json.data.length === 5 && r.json.data.every(isPost) && r.json.meta?.total === 12 && r.json.meta?.last_page === 3 && r.json.meta?.per_page === 5 && r.json.meta?.page === 1, `${r.status} ${JSON.stringify(r.json?.meta)}`);
check('list order newest first', r.json?.data?.[0]?.slug === created[11] && r.json?.data?.[4]?.slug === created[7], r.json?.data?.map(p => p.slug).join(','));
r = await anon.req('GET', `/api/posts?tag=${tagName}&per_page=5&page=3`);
check('list page 3', r.json?.data?.length === 2 && r.json?.data?.[1]?.slug === created[0], `${r.json?.data?.length}`);
r = await anon.req('GET', `/api/posts?author=${bobId}&per_page=50`);
check('list filter author', r.json?.data?.length >= 12 && r.json.data.every(p => p.author.id === bobId && p.status === 'published'), `${r.json?.data?.length}`);
r = await anon.req('GET', '/api/posts');
check('list default per_page 10', r.json?.meta?.per_page === 10 && r.json?.data?.length <= 10);
for (const q of ['per_page=0', 'per_page=51', 'page=0', 'page=abc', 'author=abc']) {
  r = await anon.req('GET', `/api/posts?${q}`);
  check(`list 422 ${q}`, has422(r), `${r.status} ${r.text.slice(0, 120)}`);
}
r = await anon.req('GET', '/api/tags');
const t = r.json?.find?.(x => x.name === tagName);
check('tags list', r.status === 200 && Array.isArray(r.json) && t?.posts_count === 12 && t?.slug === tagName, `${r.status} ${JSON.stringify(t)}`);
const names = (r.json || []).map(x => x.name);
check('tags sorted by name', names.every((n, i) => i === 0 || names[i - 1] <= n));
check('tags without published posts hidden', r.json?.every?.(x => x.posts_count >= 1));

// --- delete post cascades
r = await bob.req('DELETE', `/api/posts/${slug1}`);
check('delete post other 403', r.status === 403, `${r.status}`);
r = await alice.req('DELETE', `/api/posts/${slug1}`);
check('delete post 204', r.status === 204, `${r.status}`);
r = await anon.req('GET', `/api/posts/${slug1}`);
check('deleted post 404', r.status === 404, `${r.status}`);
r = await alice.req('DELETE', `/api/comments/${c2}`);
check('comments cascaded', r.status === 404, `${r.status}`);

// --- HTML
const xssTitle = `<script>alert(1)</script> XSS ${run}`;
r = await alice.req('POST', '/api/posts', { title: xssTitle, body: 'Body with <img src=x onerror=alert(1)>', status: 'published' });
const xssSlug = r.json?.slug;
await bob.req('POST', `/api/posts/${xssSlug}/comments`, { body: 'nice <i>post</i>' });
r = await anon.req('GET', '/', undefined, { accept: 'text/html' });
check('home html', r.status === 200 && r.type.includes('text/html'), `${r.status} ${r.type}`);
check('home lists latest with link', r.text.includes(`href="/posts/${xssSlug}"`) && r.text.includes(`href="/posts/${created[11]}"`), r.text.slice(0, 200));
check('home escapes', r.text.includes('&lt;script&gt;alert(1)&lt;/script&gt;') && !r.text.includes('<script>alert(1)</script>'));
check('home max 10 posts', (r.text.match(/href="\/posts\//g) || []).length === 10, `${(r.text.match(/href="\/posts\//g) || []).length}`);
r = await anon.req('GET', `/posts/${xssSlug}`, undefined, { accept: 'text/html' });
check('post html', r.status === 200 && r.type.includes('text/html') && /<h1[^>]*>[^<]*&lt;script&gt;/.test(r.text), `${r.status}`);
check('post html escapes body + comment', r.text.includes('&lt;img') && !r.text.includes('<img src=x') && r.text.includes('nice &lt;i&gt;post&lt;/i&gt;') && r.text.includes('Alice'));
r = await anon.req('GET', `/posts/${symSlug}`, undefined, { accept: 'text/html' });
check('draft html 404', r.status === 404, `${r.status}`);

// --- rate limit (last: blocks this email for a minute)
const victim = `victim-${run}@example.com`;
await new Client().req('POST', '/api/register', { name: 'V', email: victim, password: 'secret-pass-4' });
const codes = [];
for (let i = 0; i < 6; i++) codes.push((await new Client().req('POST', '/api/login', { email: victim, password: 'bad-password' })).status);
check('login throttle 5 then 429', codes.slice(0, 5).every(c => c === 422) && codes[5] === 429, codes.join(','));
r = await new Client().req('POST', '/api/login', { email: victim, password: 'secret-pass-4' });
check('throttle applies to valid password too', r.status === 429, `${r.status}`);

console.log(`\n${pass} passed, ${fail} failed`);
process.exit(fail ? 1 : 0);
