use std::{
    collections::{HashMap, VecDeque},
    str::FromStr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post},
};
use minijinja::{Environment, context};
use serde_json::{Map, Value, json};
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow, SqliteSynchronous},
};
use tokio::sync::mpsc;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ','now')";

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, email TEXT NOT NULL UNIQUE COLLATE NOCASE, password TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS sessions (token TEXT PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE);
CREATE TABLE IF NOT EXISTS posts (id INTEGER PRIMARY KEY, author_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  title TEXT NOT NULL, slug TEXT NOT NULL UNIQUE, body TEXT NOT NULL, status TEXT NOT NULL, word_count INTEGER,
  published_at TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS posts_pub ON posts(status, published_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS posts_author ON posts(author_id);
CREATE TABLE IF NOT EXISTS comments (id INTEGER PRIMARY KEY, post_id INTEGER NOT NULL REFERENCES posts(id) ON DELETE CASCADE,
  author_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE, body TEXT NOT NULL, created_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS comments_post ON comments(post_id, id);
CREATE TABLE IF NOT EXISTS tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, slug TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS tags_slug ON tags(slug);
CREATE TABLE IF NOT EXISTS post_tags (post_id INTEGER NOT NULL REFERENCES posts(id) ON DELETE CASCADE,
  tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE, PRIMARY KEY (post_id, tag_id));
CREATE INDEX IF NOT EXISTS post_tags_tag ON post_tags(tag_id);
"#;

const POST_SELECT: &str = "SELECT p.id, p.title, p.slug, p.body, p.status, p.author_id, u.name, \
 (SELECT COUNT(*) FROM comments c WHERE c.post_id = p.id), p.word_count, p.published_at, p.created_at, p.updated_at, \
 (SELECT group_concat(t.name, char(31)) FROM post_tags pt JOIN tags t ON t.id = pt.tag_id WHERE pt.post_id = p.id) \
 FROM posts p JOIN users u ON u.id = p.author_id";

const HOME_TPL: &str = r#"<!DOCTYPE html>
<html><head><meta charset="utf-8"><title>Blog</title></head><body>
<h1>Latest posts</h1>
<ul>{% for p in posts %}
<li><a href="/posts/{{ p.slug }}">{{ p.title }}</a> by {{ p.author.name }}</li>{% endfor %}
</ul></body></html>"#;

const POST_TPL: &str = r#"<!DOCTYPE html>
<html><head><meta charset="utf-8"><title>{{ post.title }}</title></head><body>
<h1>{{ post.title }}</h1>
<p>By {{ post.author.name }}</p>
<div>{{ post.body }}</div>
<h2>Comments</h2>
<ul>{% for c in comments %}
<li><strong>{{ c.author.name }}</strong>: {{ c.body }}</li>{% endfor %}
</ul></body></html>"#;

struct AppState {
    db: SqlitePool,
    jobs: mpsc::UnboundedSender<i64>,
    attempts: Mutex<HashMap<String, VecDeque<Instant>>>,
    slug_lock: tokio::sync::Mutex<()>,
    env: Environment<'static>,
}
type St = State<Arc<AppState>>;

struct AuthUser {
    id: i64,
    name: String,
    email: String,
    token: String,
}

enum ApiError {
    Status(StatusCode),
    Invalid(Map<String, Value>),
    Internal,
}
type ApiResult<T = Response> = Result<T, ApiError>;

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        eprintln!("db error: {e}");
        ApiError::Internal
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            ApiError::Status(s) => s.into_response(),
            ApiError::Invalid(errors) => {
                (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({"message": "The given data was invalid.", "errors": errors}))).into_response()
            }
            ApiError::Internal => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
    }
}

/// Accumulates field validation messages; empty means valid.
#[derive(Default)]
struct Errors(Map<String, Value>);
impl Errors {
    fn add(&mut self, field: &str, msg: &str) {
        let e = self.0.entry(field).or_insert_with(|| Value::Array(vec![]));
        if let Value::Array(a) = e {
            a.push(Value::String(msg.into()));
        }
    }
    fn check(self) -> ApiResult<()> {
        if self.0.is_empty() { Ok(()) } else { Err(ApiError::Invalid(self.0)) }
    }
}

fn invalid(field: &str, msg: &str) -> ApiError {
    let mut e = Errors::default();
    e.add(field, msg);
    ApiError::Invalid(e.0)
}

fn parse_json(body: &Bytes) -> ApiResult<Map<String, Value>> {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(invalid("body", "The request body must be a valid JSON object.")),
    }
}

fn slugify(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

fn valid_email(e: &str) -> bool {
    if e.len() > 254 || e.chars().any(|c| c.is_whitespace()) {
        return false;
    }
    match e.split_once('@') {
        Some((l, d)) => !l.is_empty() && !d.contains('@') && d.contains('.') && !d.starts_with('.') && !d.ends_with('.'),
        None => false,
    }
}

fn new_token() -> String {
    let b: [u8; 32] = rand::random();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn token_from(headers: &HeaderMap) -> Option<String> {
    if let Some(t) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")) {
        return Some(t.trim().to_string());
    }
    headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|p| {
        let (k, v) = p.trim().split_once('=')?;
        (k == "session" && !v.is_empty()).then(|| v.to_string())
    })
}

async fn current_user(st: &AppState, headers: &HeaderMap) -> ApiResult<Option<AuthUser>> {
    let Some(token) = token_from(headers) else { return Ok(None) };
    if token.len() != 64 {
        return Ok(None);
    }
    let row = sqlx::query("SELECT u.id, u.name, u.email FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.token = ?")
        .bind(&token)
        .fetch_optional(&st.db)
        .await?;
    Ok(row.map(|r| AuthUser { id: r.get(0), name: r.get(1), email: r.get(2), token }))
}

async fn require_user(st: &AppState, headers: &HeaderMap) -> ApiResult<AuthUser> {
    current_user(st, headers).await?.ok_or(ApiError::Status(StatusCode::UNAUTHORIZED))
}

fn session_cookie(token: &str) -> HeaderValue {
    HeaderValue::from_str(&format!("session={token}; HttpOnly; Path=/; SameSite=Lax; Max-Age=2592000")).unwrap()
}

async fn start_session(st: &AppState, user_id: i64, name: String, email: String, status: StatusCode) -> ApiResult {
    let token = new_token();
    sqlx::query("INSERT INTO sessions (token, user_id) VALUES (?, ?)").bind(&token).bind(user_id).execute(&st.db).await?;
    let mut res = (status, Json(json!({"id": user_id, "name": name, "email": email, "token": token}))).into_response();
    res.headers_mut().insert(header::SET_COOKIE, session_cookie(&token));
    Ok(res)
}

// ---------- auth handlers

async fn register(State(st): St, body: Bytes) -> ApiResult {
    let m = parse_json(&body)?;
    let mut e = Errors::default();
    let name = m.get("name").and_then(Value::as_str).map(str::trim).unwrap_or("");
    let email = m.get("email").and_then(Value::as_str).map(str::trim).unwrap_or("");
    let password = m.get("password").and_then(Value::as_str).unwrap_or("");
    let nlen = name.chars().count();
    if nlen == 0 || nlen > 100 {
        e.add("name", "The name must be between 1 and 100 characters.");
    }
    if !valid_email(email) {
        e.add("email", "The email must be a valid email address.");
    }
    if password.chars().count() < 8 {
        e.add("password", "The password must be at least 8 characters.");
    }
    e.check()?;
    let email = email.to_string();
    let hash = {
        let pw = password.to_string();
        tokio::task::spawn_blocking(move || Argon2::default().hash_password(pw.as_bytes()).map(|h| h.to_string()))
            .await
            .map_err(|_| ApiError::Internal)?
            .map_err(|_| ApiError::Internal)?
    };
    let res = sqlx::query("INSERT INTO users (name, email, password) VALUES (?, ?, ?)")
        .bind(name)
        .bind(&email)
        .bind(&hash)
        .execute(&st.db)
        .await;
    let id = match res {
        Ok(r) => r.last_insert_rowid(),
        Err(sqlx::Error::Database(d)) if d.is_unique_violation() => {
            return Err(invalid("email", "The email has already been taken."));
        }
        Err(e) => return Err(e.into()),
    };
    start_session(&st, id, name.to_string(), email, StatusCode::CREATED).await
}

/// Returns true when this attempt exceeds 5 per 60 s for the email.
fn throttled(st: &AppState, email: &str) -> bool {
    let now = Instant::now();
    let mut map = st.attempts.lock().unwrap();
    if map.len() > 10_000 {
        map.retain(|_, q| q.back().is_some_and(|t| now.duration_since(*t) < Duration::from_secs(60)));
    }
    let q = map.entry(email.to_string()).or_default();
    while q.front().is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60)) {
        q.pop_front();
    }
    if q.len() >= 5 {
        return true;
    }
    q.push_back(now);
    false
}

async fn login(State(st): St, body: Bytes) -> ApiResult {
    let m = parse_json(&body)?;
    let email = m.get("email").and_then(Value::as_str).map(str::trim).unwrap_or("").to_lowercase();
    let password = m.get("password").and_then(Value::as_str).unwrap_or("").to_string();
    if email.is_empty() || password.is_empty() {
        let mut e = Errors::default();
        if email.is_empty() {
            e.add("email", "The email field is required.");
        }
        if password.is_empty() {
            e.add("password", "The password field is required.");
        }
        return Err(ApiError::Invalid(e.0));
    }
    if throttled(&st, &email) {
        return Err(ApiError::Status(StatusCode::TOO_MANY_REQUESTS));
    }
    let row = sqlx::query("SELECT id, name, email, password FROM users WHERE email = ?").bind(&email).fetch_optional(&st.db).await?;
    let bad = || invalid("email", "These credentials do not match our records.");
    let Some(row) = row else { return Err(bad()) };
    let hash: String = row.get(3);
    let ok = tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash).map(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok()).unwrap_or(false)
    })
    .await
    .map_err(|_| ApiError::Internal)?;
    if !ok {
        return Err(bad());
    }
    start_session(&st, row.get(0), row.get(1), row.get(2), StatusCode::OK).await
}

async fn logout(State(st): St, headers: HeaderMap) -> ApiResult {
    let u = require_user(&st, &headers).await?;
    sqlx::query("DELETE FROM sessions WHERE token = ?").bind(&u.token).execute(&st.db).await?;
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_static("session=; HttpOnly; Path=/; SameSite=Lax; Max-Age=0"));
    Ok(res)
}

async fn me(State(st): St, headers: HeaderMap) -> ApiResult {
    let u = require_user(&st, &headers).await?;
    Ok(Json(json!({"id": u.id, "name": u.name, "email": u.email})).into_response())
}

// ---------- posts

fn post_json(r: &SqliteRow) -> Value {
    let tags: Option<String> = r.get(12);
    let mut tags: Vec<&str> = tags.as_deref().map(|t| t.split('\u{1f}').collect()).unwrap_or_default();
    tags.sort_unstable();
    json!({
        "id": r.get::<i64, _>(0), "title": r.get::<String, _>(1), "slug": r.get::<String, _>(2), "body": r.get::<String, _>(3),
        "status": r.get::<String, _>(4), "author": {"id": r.get::<i64, _>(5), "name": r.get::<String, _>(6)},
        "tags": tags, "comments_count": r.get::<i64, _>(7), "word_count": r.get::<Option<i64>, _>(8),
        "published_at": r.get::<Option<String>, _>(9), "created_at": r.get::<String, _>(10), "updated_at": r.get::<String, _>(11),
    })
}

async fn fetch_post(st: &AppState, slug: &str) -> ApiResult<Option<SqliteRow>> {
    let sql = format!("{POST_SELECT} WHERE p.slug = ?");
    Ok(sqlx::query(sqlx::AssertSqlSafe(sql)).bind(slug).fetch_optional(&st.db).await?)
}

async fn fetch_post_by_id(st: &AppState, id: i64) -> ApiResult<Value> {
    let sql = format!("{POST_SELECT} WHERE p.id = ?");
    let r = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(id).fetch_one(&st.db).await?;
    Ok(post_json(&r))
}

/// Post visible to viewer: published, or draft owned by viewer.
fn visible(r: &SqliteRow, viewer: Option<&AuthUser>) -> bool {
    r.get::<String, _>(4) == "published" || viewer.is_some_and(|u| u.id == r.get::<i64, _>(5))
}

fn int_param(q: &HashMap<String, String>, key: &str, def: i64, min: i64, max: i64, e: &mut Errors) -> i64 {
    match q.get(key) {
        None => def,
        Some(v) => match v.trim().parse::<i64>() {
            Ok(n) if n >= min && n <= max => n,
            _ => {
                e.add(key, &format!("The {key} must be an integer between {min} and {max}."));
                def
            }
        },
    }
}

async fn list_posts(State(st): St, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let mut e = Errors::default();
    let page = int_param(&q, "page", 1, 1, i64::MAX / 100, &mut e);
    let per_page = int_param(&q, "per_page", 10, 1, 50, &mut e);
    let author = q.get("author").map(|_| int_param(&q, "author", 0, i64::MIN, i64::MAX, &mut e));
    e.check()?;
    let tag = q.get("tag").filter(|t| !t.is_empty());
    let mut filter = String::from(" WHERE p.status = 'published'");
    if author.is_some() {
        filter.push_str(" AND p.author_id = ?");
    }
    if tag.is_some() {
        filter.push_str(" AND EXISTS (SELECT 1 FROM post_tags pt JOIN tags t ON t.id = pt.tag_id WHERE pt.post_id = p.id AND t.slug = ?)");
    }
    let count_sql = format!("SELECT COUNT(*) FROM posts p{filter}");
    let mut cq = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(count_sql));
    if let Some(a) = author {
        cq = cq.bind(a);
    }
    if let Some(t) = tag {
        cq = cq.bind(t);
    }
    let total = cq.fetch_one(&st.db).await?;
    let list_sql = format!("{POST_SELECT}{filter} ORDER BY p.published_at DESC, p.id DESC LIMIT ? OFFSET ?");
    let mut lq = sqlx::query(sqlx::AssertSqlSafe(list_sql));
    if let Some(a) = author {
        lq = lq.bind(a);
    }
    if let Some(t) = tag {
        lq = lq.bind(t);
    }
    let rows = lq.bind(per_page).bind((page - 1) * per_page).fetch_all(&st.db).await?;
    let data: Vec<Value> = rows.iter().map(post_json).collect();
    let last_page = ((total + per_page - 1) / per_page).max(1);
    Ok(Json(json!({"data": data, "meta": {"page": page, "per_page": per_page, "total": total, "last_page": last_page}})).into_response())
}

async fn show_post(State(st): St, headers: HeaderMap, Path(slug): Path<String>) -> ApiResult {
    let viewer = current_user(&st, &headers).await?;
    match fetch_post(&st, &slug).await? {
        Some(r) if visible(&r, viewer.as_ref()) => Ok(Json(post_json(&r)).into_response()),
        _ => Err(ApiError::Status(StatusCode::NOT_FOUND)),
    }
}

/// Validated post fields; None means "not provided".
#[derive(Default)]
struct PostInput {
    title: Option<String>,
    body: Option<String>,
    status: Option<String>,
    tags: Option<Vec<String>>,
}

fn validate_post(m: &Map<String, Value>, partial: bool) -> ApiResult<PostInput> {
    let mut e = Errors::default();
    let mut out = PostInput::default();
    match m.get("title") {
        Some(Value::String(t)) => {
            let t = t.trim();
            let n = t.chars().count();
            if n == 0 || n > 200 {
                e.add("title", "The title must be between 1 and 200 characters.");
            } else {
                out.title = Some(t.to_string());
            }
        }
        None if partial => {}
        _ => e.add("title", "The title field is required and must be a string."),
    }
    match m.get("body") {
        Some(Value::String(b)) => {
            let n = b.chars().count();
            if b.trim().is_empty() || n > 50000 {
                e.add("body", "The body must be between 1 and 50000 characters.");
            } else {
                out.body = Some(b.clone());
            }
        }
        None if partial => {}
        _ => e.add("body", "The body field is required and must be a string."),
    }
    match m.get("status") {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) if s == "draft" || s == "published" => out.status = Some(s.clone()),
        _ => e.add("status", "The status must be draft or published."),
    }
    match m.get("tags") {
        None | Some(Value::Null) => {}
        Some(Value::Array(a)) => {
            if a.len() > 10 {
                e.add("tags", "The tags may not have more than 10 items.");
            } else {
                let mut tags = Vec::new();
                for v in a {
                    match v.as_str().map(|s| s.trim().to_lowercase()) {
                        Some(s) if !s.is_empty() && s.chars().count() <= 30 => {
                            if !tags.contains(&s) {
                                tags.push(s)
                            }
                        }
                        _ => {
                            e.add("tags", "Each tag must be a string between 1 and 30 characters.");
                            break;
                        }
                    }
                }
                out.tags = Some(tags);
            }
        }
        _ => e.add("tags", "The tags must be an array."),
    }
    e.check()?;
    Ok(out)
}

async fn set_tags(tx: &mut sqlx::SqliteConnection, post_id: i64, tags: &[String]) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM post_tags WHERE post_id = ?").bind(post_id).execute(&mut *tx).await?;
    for name in tags {
        let mut slug = slugify(name);
        if slug.is_empty() {
            slug = "tag".into();
        }
        sqlx::query("INSERT INTO tags (name, slug) VALUES (?, ?) ON CONFLICT(name) DO NOTHING").bind(name).bind(&slug).execute(&mut *tx).await?;
        sqlx::query("INSERT OR IGNORE INTO post_tags (post_id, tag_id) SELECT ?, id FROM tags WHERE name = ?")
            .bind(post_id)
            .bind(name)
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

async fn create_post(State(st): St, headers: HeaderMap, body: Bytes) -> ApiResult {
    let u = require_user(&st, &headers).await?;
    let m = parse_json(&body)?;
    let input = validate_post(&m, false)?;
    let title = input.title.unwrap();
    let body = input.body.unwrap();
    let status = input.status.unwrap_or_else(|| "draft".into());
    let published = status == "published";
    let mut base = slugify(&title);
    if base.is_empty() {
        base = "post".into();
    }
    let id = {
        // Serialize slug allocation so concurrent creates cannot pick the same suffix.
        let _g = st.slug_lock.lock().await;
        let taken: Vec<String> = sqlx::query_scalar("SELECT slug FROM posts WHERE slug = ? OR slug LIKE ? || '-%'")
            .bind(&base)
            .bind(&base)
            .fetch_all(&st.db)
            .await?;
        let mut slug = base.clone();
        let mut n = 2;
        while taken.contains(&slug) {
            slug = format!("{base}-{n}");
            n += 1;
        }
        let mut tx = st.db.begin().await?;
        let sql = format!(
            "INSERT INTO posts (author_id, title, slug, body, status, published_at, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, CASE WHEN ? THEN {NOW} END, {NOW}, {NOW})"
        );
        let id = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(u.id)
            .bind(&title)
            .bind(&slug)
            .bind(&body)
            .bind(&status)
            .bind(published)
            .execute(&mut *tx)
            .await?
            .last_insert_rowid();
        if let Some(tags) = &input.tags {
            set_tags(&mut tx, id, tags).await?;
        }
        tx.commit().await?;
        id
    };
    if published {
        let _ = st.jobs.send(id);
    }
    Ok((StatusCode::CREATED, Json(fetch_post_by_id(&st, id).await?)).into_response())
}

/// Loads a post and enforces authentication, existence and ownership in that order.
async fn owned_post(st: &AppState, headers: &HeaderMap, slug: &str) -> ApiResult<SqliteRow> {
    let u = require_user(st, headers).await?;
    let r = fetch_post(st, slug).await?.ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    if r.get::<i64, _>(5) != u.id {
        return Err(ApiError::Status(StatusCode::FORBIDDEN));
    }
    Ok(r)
}

async fn update_post(State(st): St, headers: HeaderMap, Path(slug): Path<String>, body: Bytes) -> ApiResult {
    let r = owned_post(&st, &headers, &slug).await?;
    let m = parse_json(&body)?;
    let input = validate_post(&m, true)?;
    let id: i64 = r.get(0);
    let old_status: String = r.get(4);
    let old_body: String = r.get(3);
    let new_status = input.status.clone().unwrap_or(old_status.clone());
    let body_changed = input.body.as_ref().is_some_and(|b| *b != old_body);
    let enqueue = new_status == "published" && (old_status != "published" || body_changed);
    let mut tx = st.db.begin().await?;
    let sql = format!(
        "UPDATE posts SET title = COALESCE(?, title), body = COALESCE(?, body), status = ?, \
         published_at = CASE WHEN ? = 'published' AND published_at IS NULL THEN {NOW} ELSE published_at END, updated_at = {NOW} WHERE id = ?"
    );
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(&input.title)
        .bind(&input.body)
        .bind(&new_status)
        .bind(&new_status)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    if let Some(tags) = &input.tags {
        set_tags(&mut tx, id, tags).await?;
    }
    tx.commit().await?;
    if enqueue {
        let _ = st.jobs.send(id);
    }
    Ok(Json(fetch_post_by_id(&st, id).await?).into_response())
}

async fn delete_post(State(st): St, headers: HeaderMap, Path(slug): Path<String>) -> ApiResult {
    let r = owned_post(&st, &headers, &slug).await?;
    sqlx::query("DELETE FROM posts WHERE id = ?").bind(r.get::<i64, _>(0)).execute(&st.db).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---------- comments & tags

fn comment_json(r: &SqliteRow) -> Value {
    json!({"id": r.get::<i64, _>(0), "body": r.get::<String, _>(1), "author": {"id": r.get::<i64, _>(2), "name": r.get::<String, _>(3)}, "created_at": r.get::<String, _>(4)})
}

const COMMENT_SELECT: &str = "SELECT c.id, c.body, c.author_id, u.name, c.created_at FROM comments c JOIN users u ON u.id = c.author_id";

async fn comments_for(st: &AppState, post_id: i64) -> ApiResult<Vec<Value>> {
    let sql = format!("{COMMENT_SELECT} WHERE c.post_id = ? ORDER BY c.id");
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(post_id).fetch_all(&st.db).await?;
    Ok(rows.iter().map(comment_json).collect())
}

async fn list_comments(State(st): St, headers: HeaderMap, Path(slug): Path<String>) -> ApiResult {
    let viewer = current_user(&st, &headers).await?;
    match fetch_post(&st, &slug).await? {
        Some(r) if visible(&r, viewer.as_ref()) => Ok(Json(comments_for(&st, r.get(0)).await?).into_response()),
        _ => Err(ApiError::Status(StatusCode::NOT_FOUND)),
    }
}

async fn create_comment(State(st): St, headers: HeaderMap, Path(slug): Path<String>, body: Bytes) -> ApiResult {
    let u = require_user(&st, &headers).await?;
    let post_id: i64 = sqlx::query_scalar("SELECT id FROM posts WHERE slug = ? AND status = 'published'")
        .bind(&slug)
        .fetch_optional(&st.db)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    let m = parse_json(&body)?;
    let text = match m.get("body") {
        Some(Value::String(b)) => b.trim().to_string(),
        _ => String::new(),
    };
    let n = text.chars().count();
    if n == 0 || n > 1000 {
        return Err(invalid("body", "The body must be between 1 and 1000 characters."));
    }
    let sql = format!("INSERT INTO comments (post_id, author_id, body, created_at) VALUES (?, ?, ?, {NOW})");
    let id = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(post_id).bind(u.id).bind(&text).execute(&st.db).await?.last_insert_rowid();
    let sql = format!("{COMMENT_SELECT} WHERE c.id = ?");
    let r = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(id).fetch_one(&st.db).await?;
    Ok((StatusCode::CREATED, Json(comment_json(&r))).into_response())
}

async fn delete_comment(State(st): St, headers: HeaderMap, Path(id): Path<String>) -> ApiResult {
    let u = require_user(&st, &headers).await?;
    let id: i64 = id.parse().map_err(|_| ApiError::Status(StatusCode::NOT_FOUND))?;
    let r = sqlx::query("SELECT c.author_id, p.author_id FROM comments c JOIN posts p ON p.id = c.post_id WHERE c.id = ?")
        .bind(id)
        .fetch_optional(&st.db)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    if r.get::<i64, _>(0) != u.id && r.get::<i64, _>(1) != u.id {
        return Err(ApiError::Status(StatusCode::FORBIDDEN));
    }
    sqlx::query("DELETE FROM comments WHERE id = ?").bind(id).execute(&st.db).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn list_tags(State(st): St) -> ApiResult {
    let rows = sqlx::query(
        "SELECT t.name, t.slug, COUNT(*) FROM tags t JOIN post_tags pt ON pt.tag_id = t.id JOIN posts p ON p.id = pt.post_id \
         WHERE p.status = 'published' GROUP BY t.id ORDER BY t.name",
    )
    .fetch_all(&st.db)
    .await?;
    let out: Vec<Value> = rows
        .iter()
        .map(|r| json!({"name": r.get::<String, _>(0), "slug": r.get::<String, _>(1), "posts_count": r.get::<i64, _>(2)}))
        .collect();
    Ok(Json(out).into_response())
}

// ---------- HTML

fn render(st: &AppState, name: &str, ctx: minijinja::Value) -> ApiResult {
    let html = st.env.get_template(name).and_then(|t| t.render(ctx)).map_err(|e| {
        eprintln!("template error: {e}");
        ApiError::Internal
    })?;
    Ok(Html(html).into_response())
}

async fn home(State(st): St) -> ApiResult {
    let sql = format!("{POST_SELECT} WHERE p.status = 'published' ORDER BY p.published_at DESC, p.id DESC LIMIT 10");
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql)).fetch_all(&st.db).await?;
    let posts: Vec<Value> = rows.iter().map(post_json).collect();
    render(&st, "home.html", context! { posts => minijinja::value::Serde(&posts) })
}

async fn post_page(State(st): St, Path(slug): Path<String>) -> ApiResult {
    match fetch_post(&st, &slug).await? {
        Some(r) if r.get::<String, _>(4) == "published" => {
            let comments = comments_for(&st, r.get(0)).await?;
            render(&st, "post.html", context! { post => minijinja::value::Serde(post_json(&r)), comments => minijinja::value::Serde(&comments) })
        }
        _ => Err(ApiError::Status(StatusCode::NOT_FOUND)),
    }
}

// ---------- background job worker

/// Computes word_count off the request path; runs for each enqueued post id.
async fn word_count_worker(db: SqlitePool, mut rx: mpsc::UnboundedReceiver<i64>) {
    while let Some(id) = rx.recv().await {
        let body: Option<String> = match sqlx::query_scalar("SELECT body FROM posts WHERE id = ? AND status = 'published'").bind(id).fetch_optional(&db).await {
            Ok(b) => b,
            Err(e) => {
                eprintln!("job error: {e}");
                continue;
            }
        };
        if let Some(body) = body {
            let wc = body.split_whitespace().count() as i64;
            if let Err(e) = sqlx::query("UPDATE posts SET word_count = ? WHERE id = ? AND body = ?").bind(wc).bind(id).bind(&body).execute(&db).await {
                eprintln!("job error: {e}");
            }
        }
    }
}

#[tokio::main]
async fn main() {
    let db_path = std::env::current_dir().unwrap().join("database.sqlite");
    let opts = SqliteConnectOptions::from_str("sqlite://")
        .unwrap()
        .filename(&db_path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5));
    let db = SqlitePoolOptions::new().max_connections(8).connect_with(opts).await.expect("open database");
    sqlx::raw_sql(SCHEMA).execute(&db).await.expect("create schema");

    // Re-enqueue published posts whose word_count was never computed (e.g. after a restart).
    let (tx, rx) = mpsc::unbounded_channel();
    if let Ok(ids) = sqlx::query_scalar::<_, i64>("SELECT id FROM posts WHERE status = 'published' AND word_count IS NULL").fetch_all(&db).await {
        for id in ids {
            let _ = tx.send(id);
        }
    }
    tokio::spawn(word_count_worker(db.clone(), rx));

    let mut env = Environment::new();
    // HTML-escape & < > " ' without minijinja's extra '/' escaping.
    env.set_formatter(|out, state, value| {
        if *state.auto_escape() == minijinja::AutoEscape::None || value.is_safe() || value.is_none() || value.is_undefined() {
            return minijinja::escape_formatter(out, state, value);
        }
        let s = value.to_string();
        let mut buf = String::with_capacity(s.len() + 16);
        for c in s.chars() {
            match c {
                '&' => buf.push_str("&amp;"),
                '<' => buf.push_str("&lt;"),
                '>' => buf.push_str("&gt;"),
                '"' => buf.push_str("&quot;"),
                '\'' => buf.push_str("&#39;"),
                _ => buf.push(c),
            }
        }
        out.write_str(&buf).map_err(Into::into)
    });
    env.add_template("home.html", HOME_TPL).unwrap();
    env.add_template("post.html", POST_TPL).unwrap();

    let state = Arc::new(AppState { db, jobs: tx, attempts: Mutex::new(HashMap::new()), slug_lock: tokio::sync::Mutex::new(()), env });

    let app = Router::new()
        .route("/api/hello", get(|| async { "Hello World" }))
        .route("/api/register", post(register))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/me", get(me))
        .route("/api/posts", get(list_posts).post(create_post))
        .route("/api/posts/{slug}", get(show_post).put(update_post).delete(delete_post))
        .route("/api/posts/{slug}/comments", get(list_comments).post(create_comment))
        .route("/api/comments/{id}", delete(delete_comment))
        .route("/api/tags", get(list_tags))
        .route("/", get(home))
        .route("/posts/{slug}", get(post_page))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:9002").await.unwrap();
    println!("listening on http://127.0.0.1:9002");
    axum::serve(listener, app).await.unwrap();
}
