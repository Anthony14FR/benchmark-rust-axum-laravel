use std::collections::HashMap;
use std::convert::Infallible;
use std::str::FromStr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::header::{HeaderValue, AUTHORIZATION, CONTENT_TYPE, COOKIE, SET_COOKIE};
use hyper::{Method, Request, Response, StatusCode, server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use serde_json::{Map, Value, json};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteRow, SqliteSynchronous};
use sqlx::Row;
use tokio::net::TcpListener;
use tokio::sync::Notify;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ','now')";
const MAX_BODY: usize = 1 << 20;

type Res = Response<Full<Bytes>>;

struct App {
    db: SqlitePool,
    jobs: Notify,
    // email -> attempt instants within the last 60 s
    throttle: Mutex<HashMap<String, Vec<Instant>>>,
    tpl: minijinja::Environment<'static>,
}

static APP: OnceLock<Arc<App>> = OnceLock::new();

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, email TEXT NOT NULL UNIQUE COLLATE NOCASE, password TEXT NOT NULL, created_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS sessions (token TEXT PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE, created_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS posts (id INTEGER PRIMARY KEY, author_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE, title TEXT NOT NULL, slug TEXT NOT NULL UNIQUE, body TEXT NOT NULL, status TEXT NOT NULL, word_count INTEGER, published_at TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS posts_pub ON posts(status, published_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS posts_author ON posts(author_id);
CREATE TABLE IF NOT EXISTS comments (id INTEGER PRIMARY KEY, post_id INTEGER NOT NULL REFERENCES posts(id) ON DELETE CASCADE, author_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE, body TEXT NOT NULL, created_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS comments_post ON comments(post_id, id);
CREATE TABLE IF NOT EXISTS tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, slug TEXT NOT NULL UNIQUE);
CREATE TABLE IF NOT EXISTS post_tags (post_id INTEGER NOT NULL REFERENCES posts(id) ON DELETE CASCADE, tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE, PRIMARY KEY (post_id, tag_id));
CREATE INDEX IF NOT EXISTS post_tags_tag ON post_tags(tag_id);
CREATE TABLE IF NOT EXISTS jobs (id INTEGER PRIMARY KEY, post_id INTEGER NOT NULL, created_at TEXT NOT NULL);
"#;

const HOME_TPL: &str = r#"<!DOCTYPE html>
<html><head><meta charset="utf-8"><title>Blog</title></head><body>
<h1>Latest posts</h1>
<ul>
{% for p in posts %}<li><a href="/posts/{{ p.slug }}">{{ p.title }}</a> by {{ p.author }}</li>
{% endfor %}</ul>
</body></html>"#;

const POST_TPL: &str = r#"<!DOCTYPE html>
<html><head><meta charset="utf-8"><title>{{ title }}</title></head><body>
<article><h1>{{ title }}</h1>
<p class="author">by {{ author }}</p>
<div class="body">{{ body }}</div></article>
<section><h2>Comments</h2>
{% for c in comments %}<div class="comment"><strong>{{ c.author }}</strong><p>{{ c.body }}</p></div>
{% endfor %}</section>
<p><a href="/">Home</a></p>
</body></html>"#;

#[tokio::main]
async fn main() {
    let cmd = std::env::args().nth(1).unwrap_or_else(|| "serve".into());
    let db = connect().await;
    sqlx::raw_sql(SCHEMA).execute(&db).await.expect("migrate");
    if cmd == "migrate" {
        println!("migrated");
        return;
    }
    let mut tpl = minijinja::Environment::new();
    tpl.set_auto_escape_callback(|_| minijinja::AutoEscape::Html);
    // Escape only &<>"' (minijinja's default also escapes '/', which mangles text).
    tpl.set_formatter(|out, _st, v| {
        let s = v.to_string();
        if v.is_safe() { return out.write_str(&s).map_err(|_| minijinja::Error::new(minijinja::ErrorKind::WriteFailure, "write")); }
        let mut e = String::with_capacity(s.len());
        for c in s.chars() {
            match c { '&' => e.push_str("&amp;"), '<' => e.push_str("&lt;"), '>' => e.push_str("&gt;"), '"' => e.push_str("&quot;"), '\'' => e.push_str("&#39;"), _ => e.push(c) }
        }
        out.write_str(&e).map_err(|_| minijinja::Error::new(minijinja::ErrorKind::WriteFailure, "write"))
    });
    tpl.add_template("home.html", HOME_TPL).unwrap();
    tpl.add_template("post.html", POST_TPL).unwrap();
    let app = Arc::new(App { db, jobs: Notify::new(), throttle: Mutex::new(HashMap::new()), tpl });
    let _ = APP.set(app.clone());
    tokio::spawn(worker(app.clone()));

    let listener = TcpListener::bind("127.0.0.1:9001").await.unwrap();
    println!("listening on http://127.0.0.1:9001");
    loop {
        let Ok((stream, _)) = listener.accept().await else { continue };
        let _ = stream.set_nodelay(true);
        tokio::spawn(async move {
            let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), service_fn(handle)).await;
        });
    }
}

async fn connect() -> SqlitePool {
    let path = std::env::current_exe().ok().and_then(|p| p.parent()?.parent()?.parent().map(|d| d.join("app.db")))
        .filter(|p| p.parent().map(|d| d.join("Cargo.toml").exists()).unwrap_or(false))
        .unwrap_or_else(|| "app.db".into());
    let opts = SqliteConnectOptions::from_str(&format!("sqlite://{}", path.display())).unwrap()
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5));
    SqlitePoolOptions::new().max_connections(8).connect_with(opts).await.expect("db")
}

// Background queue consumer: jobs persist in the `jobs` table, processed outside the request path.
async fn worker(app: Arc<App>) {
    loop {
        let jobs = sqlx::query("SELECT id, post_id FROM jobs ORDER BY id LIMIT 100").fetch_all(&app.db).await.unwrap_or_default();
        if jobs.is_empty() {
            let _ = tokio::time::timeout(Duration::from_secs(1), app.jobs.notified()).await;
            continue;
        }
        for j in jobs {
            let (id, post_id): (i64, i64) = (j.get(0), j.get(1));
            if let Ok(Some(r)) = sqlx::query("SELECT body FROM posts WHERE id = ?").bind(post_id).fetch_optional(&app.db).await {
                let body: String = r.get(0);
                let wc = body.split_whitespace().count() as i64;
                let _ = sqlx::query("UPDATE posts SET word_count = ? WHERE id = ?").bind(wc).bind(post_id).execute(&app.db).await;
            }
            let _ = sqlx::query("DELETE FROM jobs WHERE id = ?").bind(id).execute(&app.db).await;
        }
    }
}

async fn handle(req: Request<hyper::body::Incoming>) -> Result<Res, Infallible> {
    let app = APP.get().unwrap().clone();
    Ok(match route(&app, req).await {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            status(StatusCode::INTERNAL_SERVER_ERROR)
        }
    })
}

type R = Result<Res, Box<dyn std::error::Error + Send + Sync>>;

async fn route(app: &App, req: Request<hyper::body::Incoming>) -> R {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
    let m = &method;
    match (segs.as_slice(), m) {
        (["api", "hello"], &Method::GET) => Ok(text(StatusCode::OK, "text/plain; charset=utf-8", "Hello World".into())),
        (["api", "register"], &Method::POST) => register(app, req).await,
        (["api", "login"], &Method::POST) => login(app, req).await,
        (["api", "logout"], &Method::POST) => logout(app, &req).await,
        (["api", "me"], &Method::GET) => match auth(app, &req).await? {
            Some(u) => Ok(jsonr(StatusCode::OK, &u.json())),
            None => Ok(status(StatusCode::UNAUTHORIZED)),
        },
        (["api", "posts"], &Method::GET) => list_posts(app, &query).await,
        (["api", "posts"], &Method::POST) => create_post(app, req).await,
        (["api", "posts", slug], &Method::GET) => show_post(app, &req, slug).await,
        (["api", "posts", slug], &Method::PUT) => update_post(app, req, &slug.to_string()).await,
        (["api", "posts", slug], &Method::DELETE) => delete_post(app, &req, slug).await,
        (["api", "posts", slug, "comments"], &Method::GET) => list_comments(app, &req, slug).await,
        (["api", "posts", slug, "comments"], &Method::POST) => create_comment(app, req, &slug.to_string()).await,
        (["api", "comments", id], &Method::DELETE) => delete_comment(app, &req, id).await,
        (["api", "tags"], &Method::GET) => list_tags(app).await,
        ([""], &Method::GET) => home(app).await,
        (["posts", slug], &Method::GET) => post_page(app, slug).await,
        _ => Ok(status(StatusCode::NOT_FOUND)),
    }
}

// ---------- helpers ----------

fn status(s: StatusCode) -> Res {
    Response::builder().status(s).body(Full::new(Bytes::new())).unwrap()
}

fn text(s: StatusCode, ct: &'static str, body: String) -> Res {
    Response::builder().status(s).header(CONTENT_TYPE, ct).body(Full::new(Bytes::from(body))).unwrap()
}

fn jsonr(s: StatusCode, v: &Value) -> Res {
    text(s, "application/json", serde_json::to_string(v).unwrap())
}

struct Errors(Map<String, Value>);
impl Errors {
    fn new() -> Self { Errors(Map::new()) }
    fn add(&mut self, f: &str, msg: &str) {
        self.0.entry(f.to_string()).or_insert_with(|| Value::Array(vec![])).as_array_mut().unwrap().push(Value::String(msg.into()));
    }
    fn is_empty(&self) -> bool { self.0.is_empty() }
    fn res(self) -> Res {
        jsonr(StatusCode::UNPROCESSABLE_ENTITY, &json!({"message": "The given data was invalid.", "errors": self.0}))
    }
}

fn one_err(f: &str, msg: &str) -> Res {
    let mut e = Errors::new();
    e.add(f, msg);
    e.res()
}

// Reads a JSON object body; Err(response) on oversize/invalid JSON.
async fn read_json(req: Request<hyper::body::Incoming>) -> Result<Map<String, Value>, Res> {
    let body = match Limited::new(req.into_body(), MAX_BODY).collect().await {
        Ok(b) => b.to_bytes(),
        Err(_) => return Err(status(StatusCode::PAYLOAD_TOO_LARGE)),
    };
    match serde_json::from_slice::<Value>(&body) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(one_err("body", "The request body must be a valid JSON object.")),
    }
}

struct User { id: i64, name: String, email: String }
impl User {
    fn json(&self) -> Value { json!({"id": self.id, "name": self.name, "email": self.email}) }
}

fn get_token(req: &Request<hyper::body::Incoming>) -> Option<String> {
    if let Some(t) = req.headers().get(AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")) {
        return Some(t.trim().to_string());
    }
    for h in req.headers().get_all(COOKIE) {
        let Ok(s) = h.to_str() else { continue };
        for part in s.split(';') {
            if let Some(v) = part.trim().strip_prefix("sid=") {
                return Some(v.to_string());
            }
        }
    }
    None
}

async fn auth(app: &App, req: &Request<hyper::body::Incoming>) -> Result<Option<User>, sqlx::Error> {
    let Some(tok) = get_token(req) else { return Ok(None) };
    if tok.len() != 64 { return Ok(None); }
    let row = sqlx::query("SELECT u.id, u.name, u.email FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.token = ?")
        .bind(tok).fetch_optional(&app.db).await?;
    Ok(row.map(|r| User { id: r.get(0), name: r.get(1), email: r.get(2) }))
}

fn new_token() -> String {
    let mut b = [0u8; 32];
    rand::fill(&mut b[..]);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

async fn start_session(app: &App, user: &User, code: StatusCode) -> R {
    let tok = new_token();
    sqlx::query(sqlx::AssertSqlSafe(format!("INSERT INTO sessions (token, user_id, created_at) VALUES (?, ?, {NOW})").to_string())).bind(&tok).bind(user.id).execute(&app.db).await?;
    let mut v = user.json();
    v["token"] = Value::String(tok.clone());
    let mut r = jsonr(code, &v);
    r.headers_mut().insert(SET_COOKIE, HeaderValue::from_str(&format!("sid={tok}; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000")).unwrap());
    Ok(r)
}

fn valid_email(e: &str) -> bool {
    if e.len() > 254 || e.chars().any(|c| c.is_whitespace()) { return false; }
    let Some((l, d)) = e.split_once('@') else { return false };
    !l.is_empty() && !d.contains('@') && d.contains('.') && !d.starts_with('.') && !d.ends_with('.') && !d.contains("..")
}

fn slugify(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut dash = false;
    for c in s.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if dash && !out.is_empty() { out.push('-'); }
            dash = false;
            out.push(c);
        } else {
            dash = true;
        }
    }
    out
}

async fn hash_password(pw: String) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let h = tokio::task::spawn_blocking(move || Argon2::default().hash_password(pw.as_bytes()).map(|h| h.to_string())).await?;
    h.map_err(|e| e.to_string().into())
}

async fn verify_password(pw: String, hash: String) -> bool {
    tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash).map(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok()).unwrap_or(false)
    }).await.unwrap_or(false)
}

// ---------- auth ----------

async fn register(app: &App, req: Request<hyper::body::Incoming>) -> R {
    let b = match read_json(req).await { Ok(b) => b, Err(r) => return Ok(r) };
    let mut e = Errors::new();
    let name = b.get("name").and_then(|v| v.as_str()).map(|s| s.trim().to_string());
    match &name {
        None => e.add("name", "The name field is required."),
        Some(n) if n.is_empty() => e.add("name", "The name field is required."),
        Some(n) if n.chars().count() > 100 => e.add("name", "The name may not be greater than 100 characters."),
        _ => {}
    }
    let email = b.get("email").and_then(|v| v.as_str()).map(|s| s.trim().to_string());
    match &email {
        Some(m) if valid_email(m) => {
            if sqlx::query("SELECT 1 FROM users WHERE email = ? COLLATE NOCASE").bind(m).fetch_optional(&app.db).await?.is_some() {
                e.add("email", "The email has already been taken.");
            }
        }
        _ => e.add("email", "The email must be a valid email address."),
    }
    let pw = b.get("password").and_then(|v| v.as_str()).map(|s| s.to_string());
    match &pw {
        Some(p) if p.chars().count() >= 8 && p.len() <= 1024 => {}
        _ => e.add("password", "The password must be at least 8 characters."),
    }
    if !e.is_empty() { return Ok(e.res()); }
    let (name, email) = (name.unwrap(), email.unwrap());
    let hash = hash_password(pw.unwrap()).await?;
    let res = sqlx::query(sqlx::AssertSqlSafe(format!("INSERT INTO users (name, email, password, created_at) VALUES (?, ?, ?, {NOW})").to_string()))
        .bind(&name).bind(&email).bind(&hash).execute(&app.db).await;
    let id = match res {
        Ok(r) => r.last_insert_rowid(),
        Err(sqlx::Error::Database(d)) if d.is_unique_violation() => return Ok(one_err("email", "The email has already been taken.")),
        Err(x) => return Err(x.into()),
    };
    start_session(app, &User { id, name, email }, StatusCode::CREATED).await
}

// Returns false when the email exceeded 5 attempts in the last 60 s; records this attempt.
fn throttle_hit(app: &App, email: &str) -> bool {
    let now = Instant::now();
    let mut m = app.throttle.lock().unwrap();
    if m.len() > 10_000 {
        m.retain(|_, v| v.iter().any(|t| now.duration_since(*t) < Duration::from_secs(60)));
    }
    let v = m.entry(email.to_lowercase()).or_default();
    v.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
    if v.len() >= 5 { return false; }
    v.push(now);
    true
}

async fn login(app: &App, req: Request<hyper::body::Incoming>) -> R {
    let b = match read_json(req).await { Ok(b) => b, Err(r) => return Ok(r) };
    let email = b.get("email").and_then(|v| v.as_str()).map(|s| s.trim().to_string()).unwrap_or_default();
    let pw = b.get("password").and_then(|v| v.as_str()).map(|s| s.to_string()).unwrap_or_default();
    if email.is_empty() || pw.is_empty() {
        return Ok(one_err("email", "The email and password fields are required."));
    }
    if !throttle_hit(app, &email) {
        return Ok(text(StatusCode::TOO_MANY_REQUESTS, "application/json", r#"{"message":"Too many login attempts."}"#.into()));
    }
    let row = sqlx::query("SELECT id, name, email, password FROM users WHERE email = ? COLLATE NOCASE").bind(&email).fetch_optional(&app.db).await?;
    if let Some(r) = row {
        let hash: String = r.get(3);
        if verify_password(pw, hash).await {
            return start_session(app, &User { id: r.get(0), name: r.get(1), email: r.get(2) }, StatusCode::OK).await;
        }
    }
    Ok(one_err("email", "These credentials do not match our records."))
}

async fn logout(app: &App, req: &Request<hyper::body::Incoming>) -> R {
    if auth(app, req).await?.is_none() { return Ok(status(StatusCode::UNAUTHORIZED)); }
    let tok = get_token(req).unwrap();
    sqlx::query("DELETE FROM sessions WHERE token = ?").bind(tok).execute(&app.db).await?;
    let mut r = status(StatusCode::NO_CONTENT);
    r.headers_mut().insert(SET_COOKIE, HeaderValue::from_static("sid=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"));
    Ok(r)
}

// ---------- posts ----------

const POST_SELECT: &str = "SELECT p.id, p.title, p.slug, p.body, p.status, p.author_id, u.name, \
    (SELECT COUNT(*) FROM comments c WHERE c.post_id = p.id), p.word_count, p.published_at, p.created_at, p.updated_at \
    FROM posts p JOIN users u ON u.id = p.author_id";

struct Post { id: i64, author_id: i64, status: String, v: Value }

fn row_post(r: &SqliteRow) -> Post {
    let id: i64 = r.get(0);
    let author_id: i64 = r.get(5);
    let status: String = r.get(4);
    let v = json!({
        "id": id, "title": r.get::<String, _>(1), "slug": r.get::<String, _>(2), "body": r.get::<String, _>(3),
        "status": status, "author": {"id": author_id, "name": r.get::<String, _>(6)}, "tags": [],
        "comments_count": r.get::<i64, _>(7), "word_count": r.get::<Option<i64>, _>(8),
        "published_at": r.get::<Option<String>, _>(9), "created_at": r.get::<String, _>(10), "updated_at": r.get::<String, _>(11),
    });
    Post { id, author_id, status, v }
}

async fn attach_tags(app: &App, posts: &mut [Post]) -> Result<(), sqlx::Error> {
    if posts.is_empty() { return Ok(()); }
    let ph = vec!["?"; posts.len()].join(",");
    let sql = format!("SELECT pt.post_id, t.name FROM post_tags pt JOIN tags t ON t.id = pt.tag_id WHERE pt.post_id IN ({ph}) ORDER BY t.name");
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_string()));
    for p in posts.iter() { q = q.bind(p.id); }
    let rows = q.fetch_all(&app.db).await?;
    let mut map: HashMap<i64, Vec<Value>> = HashMap::new();
    for r in rows { map.entry(r.get(0)).or_default().push(Value::String(r.get(1))); }
    for p in posts.iter_mut() {
        if let Some(t) = map.remove(&p.id) { p.v["tags"] = Value::Array(t); }
    }
    Ok(())
}

async fn find_post(app: &App, slug: &str) -> Result<Option<Post>, sqlx::Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!("{POST_SELECT} WHERE p.slug = ?").to_string())).bind(slug).fetch_optional(&app.db).await?;
    let Some(r) = row else { return Ok(None) };
    let mut v = [row_post(&r)];
    attach_tags(app, &mut v).await?;
    let [p] = v;
    Ok(Some(p))
}

fn parse_query(q: &str) -> HashMap<String, String> {
    q.split('&').filter(|s| !s.is_empty()).map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (pct_decode(k), pct_decode(v))
    }).collect()
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(x) => { out.push(x); i += 2; }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn list_posts(app: &App, query: &str) -> R {
    let q = parse_query(query);
    let mut e = Errors::new();
    let mut int = |k: &str, def: i64, min: i64, max: i64| -> Option<i64> {
        match q.get(k) {
            None => Some(def),
            Some(s) => match s.parse::<i64>() {
                Ok(n) if n >= min && n <= max => Some(n),
                _ => { e.add(k, &format!("The {k} field is invalid.")); None }
            },
        }
    };
    let page = int("page", 1, 1, 1_000_000_000);
    let per_page = int("per_page", 10, 1, 50);
    let author = if q.contains_key("author") { int("author", 0, 1, i64::MAX) } else { None };
    if !e.is_empty() { return Ok(e.res()); }
    let (page, per_page) = (page.unwrap(), per_page.unwrap());
    let tag = q.get("tag").filter(|s| !s.is_empty()).cloned();

    let mut wh = String::from(" WHERE p.status = 'published'");
    if author.is_some() { wh.push_str(" AND p.author_id = ?"); }
    if tag.is_some() { wh.push_str(" AND EXISTS (SELECT 1 FROM post_tags pt JOIN tags t ON t.id = pt.tag_id WHERE pt.post_id = p.id AND t.slug = ?)"); }

    let csql = format!("SELECT COUNT(*) FROM posts p{wh}");
    let mut cq = sqlx::query(sqlx::AssertSqlSafe(csql.to_string()));
    if let Some(a) = author { cq = cq.bind(a); }
    if let Some(t) = &tag { cq = cq.bind(t); }
    let total: i64 = cq.fetch_one(&app.db).await?.get(0);

    let sql = format!("{POST_SELECT}{wh} ORDER BY p.published_at DESC, p.id DESC LIMIT ? OFFSET ?");
    let mut lq = sqlx::query(sqlx::AssertSqlSafe(sql.to_string()));
    if let Some(a) = author { lq = lq.bind(a); }
    if let Some(t) = &tag { lq = lq.bind(t); }
    let rows = lq.bind(per_page).bind((page - 1).saturating_mul(per_page)).fetch_all(&app.db).await?;
    let mut posts: Vec<Post> = rows.iter().map(row_post).collect();
    attach_tags(app, &mut posts).await?;
    let last_page = std::cmp::max(1, (total + per_page - 1) / per_page);
    Ok(jsonr(StatusCode::OK, &json!({
        "data": posts.into_iter().map(|p| p.v).collect::<Vec<_>>(),
        "meta": {"page": page, "per_page": per_page, "total": total, "last_page": last_page}
    })))
}

async fn show_post(app: &App, req: &Request<hyper::body::Incoming>, slug: &str) -> R {
    let Some(p) = find_post(app, slug).await? else { return Ok(status(StatusCode::NOT_FOUND)) };
    if p.status != "published" {
        let u = auth(app, req).await?;
        if u.map(|u| u.id) != Some(p.author_id) { return Ok(status(StatusCode::NOT_FOUND)); }
    }
    Ok(jsonr(StatusCode::OK, &p.v))
}

struct PostInput { title: Option<String>, body: Option<String>, status: Option<String>, tags: Option<Vec<String>> }

fn validate_post(b: &Map<String, Value>, partial: bool) -> Result<PostInput, Res> {
    let mut e = Errors::new();
    let mut inp = PostInput { title: None, body: None, status: None, tags: None };
    match b.get("title") {
        None | Some(Value::Null) if partial => {}
        Some(Value::String(s)) => {
            let t = s.trim();
            let n = t.chars().count();
            if n == 0 { e.add("title", "The title field is required."); }
            else if n > 200 { e.add("title", "The title may not be greater than 200 characters."); }
            else { inp.title = Some(t.to_string()); }
        }
        _ => e.add("title", "The title field is required."),
    }
    match b.get("body") {
        None | Some(Value::Null) if partial => {}
        Some(Value::String(s)) => {
            let n = s.chars().count();
            if s.trim().is_empty() { e.add("body", "The body field is required."); }
            else if n > 50000 { e.add("body", "The body may not be greater than 50000 characters."); }
            else { inp.body = Some(s.clone()); }
        }
        _ => e.add("body", "The body field is required."),
    }
    match b.get("status") {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) if s == "draft" || s == "published" => inp.status = Some(s.clone()),
        _ => e.add("status", "The selected status is invalid."),
    }
    match b.get("tags") {
        None | Some(Value::Null) => {}
        Some(Value::Array(a)) => {
            if a.len() > 10 { e.add("tags", "The tags may not have more than 10 items."); }
            else {
                let mut out: Vec<String> = Vec::new();
                for (i, t) in a.iter().enumerate() {
                    match t.as_str().map(|s| s.trim().to_lowercase()) {
                        Some(s) if !s.is_empty() && s.chars().count() <= 30 => { if !out.contains(&s) { out.push(s); } }
                        _ => e.add(&format!("tags.{i}"), "Each tag must be a string of 1 to 30 characters."),
                    }
                }
                inp.tags = Some(out);
            }
        }
        _ => e.add("tags", "The tags must be an array."),
    }
    if e.is_empty() { Ok(inp) } else { Err(e.res()) }
}

async fn unique_slug(app: &App, base: &str, table: &str) -> Result<String, sqlx::Error> {
    let base = if base.is_empty() { "post".to_string() } else { base.to_string() };
    let like = format!("{}-%", base.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!("SELECT slug FROM {table} WHERE slug = ? OR slug LIKE ? ESCAPE '\\'").to_string())).bind(&base).bind(&like).fetch_all(&app.db).await?;
    let taken: std::collections::HashSet<String> = rows.iter().map(|r| r.get(0)).collect();
    if !taken.contains(&base) { return Ok(base); }
    let mut n = 2;
    loop {
        let s = format!("{base}-{n}");
        if !taken.contains(&s) { return Ok(s); }
        n += 1;
    }
}

async fn set_tags(app: &App, tx: &mut sqlx::SqliteConnection, post_id: i64, tags: &[String]) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM post_tags WHERE post_id = ?").bind(post_id).execute(&mut *tx).await?;
    for name in tags {
        let existing = sqlx::query("SELECT id FROM tags WHERE name = ?").bind(name).fetch_optional(&mut *tx).await?;
        let tag_id: i64 = match existing {
            Some(r) => r.get(0),
            None => {
                let slug = unique_slug(app, &slugify(name), "tags").await?;
                sqlx::query("INSERT INTO tags (name, slug) VALUES (?, ?)").bind(name).bind(slug).execute(&mut *tx).await?.last_insert_rowid()
            }
        };
        sqlx::query("INSERT OR IGNORE INTO post_tags (post_id, tag_id) VALUES (?, ?)").bind(post_id).bind(tag_id).execute(&mut *tx).await?;
    }
    Ok(())
}

async fn enqueue(app: &App, tx: &mut sqlx::SqliteConnection, post_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query(sqlx::AssertSqlSafe(format!("INSERT INTO jobs (post_id, created_at) VALUES (?, {NOW})").to_string())).bind(post_id).execute(&mut *tx).await?;
    let _ = app;
    Ok(())
}

async fn create_post(app: &App, req: Request<hyper::body::Incoming>) -> R {
    let Some(user) = auth(app, &req).await? else { return Ok(status(StatusCode::UNAUTHORIZED)) };
    let b = match read_json(req).await { Ok(b) => b, Err(r) => return Ok(r) };
    let inp = match validate_post(&b, false) { Ok(i) => i, Err(r) => return Ok(r) };
    let title = inp.title.unwrap();
    let st = inp.status.unwrap_or_else(|| "draft".into());
    let published = st == "published";
    let base = slugify(&title);
    let mut attempt = 0;
    let id = loop {
        let slug = unique_slug(app, &base, "posts").await?;
        let mut tx = app.db.begin().await?;
        let res = sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO posts (author_id, title, slug, body, status, published_at, created_at, updated_at) VALUES (?, ?, ?, ?, ?, CASE WHEN ? THEN {NOW} END, {NOW}, {NOW})").to_string()))
            .bind(user.id).bind(&title).bind(&slug).bind(inp.body.as_deref().unwrap()).bind(&st).bind(published)
            .execute(&mut *tx).await;
        match res {
            Ok(r) => {
                let id = r.last_insert_rowid();
                if let Some(t) = &inp.tags { set_tags(app, &mut tx, id, t).await?; }
                if published { enqueue(app, &mut tx, id).await?; }
                tx.commit().await?;
                break id;
            }
            Err(sqlx::Error::Database(d)) if d.is_unique_violation() && attempt < 5 => { attempt += 1; }
            Err(x) => return Err(x.into()),
        }
    };
    if published { app.jobs.notify_one(); }
    let p = sqlx::query(sqlx::AssertSqlSafe(format!("{POST_SELECT} WHERE p.id = ?").to_string())).bind(id).fetch_one(&app.db).await?;
    let mut v = [row_post(&p)];
    attach_tags(app, &mut v).await?;
    Ok(jsonr(StatusCode::CREATED, &v[0].v))
}

async fn update_post(app: &App, req: Request<hyper::body::Incoming>, slug: &str) -> R {
    let Some(user) = auth(app, &req).await? else { return Ok(status(StatusCode::UNAUTHORIZED)) };
    let row = sqlx::query("SELECT id, author_id, status, body FROM posts WHERE slug = ?").bind(slug).fetch_optional(&app.db).await?;
    let Some(row) = row else { return Ok(status(StatusCode::NOT_FOUND)) };
    let (id, author_id, old_status, old_body): (i64, i64, String, String) = (row.get(0), row.get(1), row.get(2), row.get(3));
    if author_id != user.id { return Ok(status(StatusCode::FORBIDDEN)); }
    let b = match read_json(req).await { Ok(b) => b, Err(r) => return Ok(r) };
    let inp = match validate_post(&b, true) { Ok(i) => i, Err(r) => return Ok(r) };
    let new_status = inp.status.clone().unwrap_or(old_status.clone());
    let body_changed = inp.body.as_ref().is_some_and(|b| *b != old_body);
    let job = new_status == "published" && (old_status != "published" || body_changed);
    let mut tx = app.db.begin().await?;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE posts SET title = COALESCE(?, title), body = COALESCE(?, body), status = ?, \
         published_at = CASE WHEN ? = 'published' THEN COALESCE(published_at, {NOW}) ELSE published_at END, updated_at = {NOW} WHERE id = ?").to_string()))
        .bind(&inp.title).bind(&inp.body).bind(&new_status).bind(&new_status).bind(id).execute(&mut *tx).await?;
    if let Some(t) = &inp.tags { set_tags(app, &mut tx, id, t).await?; }
    if job { enqueue(app, &mut tx, id).await?; }
    tx.commit().await?;
    if job { app.jobs.notify_one(); }
    let p = find_post(app, slug).await?.unwrap();
    Ok(jsonr(StatusCode::OK, &p.v))
}

async fn delete_post(app: &App, req: &Request<hyper::body::Incoming>, slug: &str) -> R {
    let Some(user) = auth(app, req).await? else { return Ok(status(StatusCode::UNAUTHORIZED)) };
    let row = sqlx::query("SELECT id, author_id FROM posts WHERE slug = ?").bind(slug).fetch_optional(&app.db).await?;
    let Some(row) = row else { return Ok(status(StatusCode::NOT_FOUND)) };
    if row.get::<i64, _>(1) != user.id { return Ok(status(StatusCode::FORBIDDEN)); }
    sqlx::query("DELETE FROM posts WHERE id = ?").bind(row.get::<i64, _>(0)).execute(&app.db).await?;
    Ok(status(StatusCode::NO_CONTENT))
}

// ---------- comments & tags ----------

const COMMENT_SELECT: &str = "SELECT c.id, c.body, c.author_id, u.name, c.created_at FROM comments c JOIN users u ON u.id = c.author_id";

fn row_comment(r: &SqliteRow) -> Value {
    json!({"id": r.get::<i64, _>(0), "body": r.get::<String, _>(1), "author": {"id": r.get::<i64, _>(2), "name": r.get::<String, _>(3)}, "created_at": r.get::<String, _>(4)})
}

async fn list_comments(app: &App, req: &Request<hyper::body::Incoming>, slug: &str) -> R {
    let row = sqlx::query("SELECT id, author_id, status FROM posts WHERE slug = ?").bind(slug).fetch_optional(&app.db).await?;
    let Some(row) = row else { return Ok(status(StatusCode::NOT_FOUND)) };
    if row.get::<String, _>(2) != "published" {
        let u = auth(app, req).await?;
        if u.map(|u| u.id) != Some(row.get::<i64, _>(1)) { return Ok(status(StatusCode::NOT_FOUND)); }
    }
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!("{COMMENT_SELECT} WHERE c.post_id = ? ORDER BY c.id").to_string())).bind(row.get::<i64, _>(0)).fetch_all(&app.db).await?;
    Ok(jsonr(StatusCode::OK, &Value::Array(rows.iter().map(row_comment).collect())))
}

async fn create_comment(app: &App, req: Request<hyper::body::Incoming>, slug: &str) -> R {
    let Some(user) = auth(app, &req).await? else { return Ok(status(StatusCode::UNAUTHORIZED)) };
    let row = sqlx::query("SELECT id FROM posts WHERE slug = ? AND status = 'published'").bind(slug).fetch_optional(&app.db).await?;
    let Some(row) = row else { return Ok(status(StatusCode::NOT_FOUND)) };
    let b = match read_json(req).await { Ok(b) => b, Err(r) => return Ok(r) };
    let body = match b.get("body").and_then(|v| v.as_str()).map(str::trim) {
        Some(s) if !s.is_empty() && s.chars().count() <= 1000 => s.to_string(),
        Some(s) if !s.is_empty() => return Ok(one_err("body", "The body may not be greater than 1000 characters.")),
        _ => return Ok(one_err("body", "The body field is required.")),
    };
    let id = sqlx::query(sqlx::AssertSqlSafe(format!("INSERT INTO comments (post_id, author_id, body, created_at) VALUES (?, ?, ?, {NOW})").to_string()))
        .bind(row.get::<i64, _>(0)).bind(user.id).bind(&body).execute(&app.db).await?.last_insert_rowid();
    let c = sqlx::query(sqlx::AssertSqlSafe(format!("{COMMENT_SELECT} WHERE c.id = ?").to_string())).bind(id).fetch_one(&app.db).await?;
    Ok(jsonr(StatusCode::CREATED, &row_comment(&c)))
}

async fn delete_comment(app: &App, req: &Request<hyper::body::Incoming>, id: &str) -> R {
    let Some(user) = auth(app, req).await? else { return Ok(status(StatusCode::UNAUTHORIZED)) };
    let Ok(id) = id.parse::<i64>() else { return Ok(status(StatusCode::NOT_FOUND)) };
    let row = sqlx::query("SELECT c.author_id, p.author_id FROM comments c JOIN posts p ON p.id = c.post_id WHERE c.id = ?").bind(id).fetch_optional(&app.db).await?;
    let Some(row) = row else { return Ok(status(StatusCode::NOT_FOUND)) };
    if row.get::<i64, _>(0) != user.id && row.get::<i64, _>(1) != user.id { return Ok(status(StatusCode::FORBIDDEN)); }
    sqlx::query("DELETE FROM comments WHERE id = ?").bind(id).execute(&app.db).await?;
    Ok(status(StatusCode::NO_CONTENT))
}

async fn list_tags(app: &App) -> R {
    let rows = sqlx::query("SELECT t.name, t.slug, COUNT(*) FROM tags t JOIN post_tags pt ON pt.tag_id = t.id JOIN posts p ON p.id = pt.post_id \
        WHERE p.status = 'published' GROUP BY t.id ORDER BY t.name").fetch_all(&app.db).await?;
    let v: Vec<Value> = rows.iter().map(|r| json!({"name": r.get::<String, _>(0), "slug": r.get::<String, _>(1), "posts_count": r.get::<i64, _>(2)})).collect();
    Ok(jsonr(StatusCode::OK, &Value::Array(v)))
}

// ---------- HTML ----------

async fn home(app: &App) -> R {
    let rows = sqlx::query("SELECT p.slug, p.title, u.name FROM posts p JOIN users u ON u.id = p.author_id WHERE p.status = 'published' ORDER BY p.published_at DESC, p.id DESC LIMIT 10")
        .fetch_all(&app.db).await?;
    let posts: Vec<minijinja::Value> = rows.iter().map(|r| minijinja::context! { slug => r.get::<String, _>(0), title => r.get::<String, _>(1), author => r.get::<String, _>(2) }).collect();
    let html = app.tpl.get_template("home.html")?.render(minijinja::context! { posts => minijinja::Value::from(&posts[..]) })?;
    Ok(text(StatusCode::OK, "text/html; charset=utf-8", html))
}

async fn post_page(app: &App, slug: &str) -> R {
    let row = sqlx::query("SELECT p.id, p.title, p.body, u.name FROM posts p JOIN users u ON u.id = p.author_id WHERE p.slug = ? AND p.status = 'published'")
        .bind(slug).fetch_optional(&app.db).await?;
    let Some(r) = row else { return Ok(text(StatusCode::NOT_FOUND, "text/html; charset=utf-8", "<h1>Not Found</h1>".into())) };
    let crow = sqlx::query("SELECT c.body, u.name FROM comments c JOIN users u ON u.id = c.author_id WHERE c.post_id = ? ORDER BY c.id")
        .bind(r.get::<i64, _>(0)).fetch_all(&app.db).await?;
    let comments: Vec<minijinja::Value> = crow.iter().map(|c| minijinja::context! { body => c.get::<String, _>(0), author => c.get::<String, _>(1) }).collect();
    let html = app.tpl.get_template("post.html")?.render(minijinja::context! {
        title => r.get::<String, _>(1), body => r.get::<String, _>(2), author => r.get::<String, _>(3), comments => minijinja::Value::from(&comments[..])
    })?;
    Ok(text(StatusCode::OK, "text/html; charset=utf-8", html))
}
