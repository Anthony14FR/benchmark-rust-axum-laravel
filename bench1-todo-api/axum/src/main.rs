use std::str::FromStr;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, RawQuery, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow, SqliteSynchronous},
};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(Serialize)]
struct Todo {
    id: i64,
    title: String,
    completed: bool,
    created_at: String,
}

fn row_to_todo(r: &SqliteRow) -> Todo {
    Todo { id: r.get(0), title: r.get(1), completed: r.get(2), created_at: r.get(3) }
}

#[derive(Serialize)]
struct Item {
    id: u32,
    name: String,
    value: f64,
    tags: [&'static str; 3],
}

fn unprocessable(field: &str, msg: &str) -> Response {
    (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({"message": msg, "errors": {field: [msg]}}))).into_response()
}

fn not_found() -> Response {
    (StatusCode::NOT_FOUND, Json(json!({"message": "Not found"}))).into_response()
}

fn internal(_: sqlx::Error) -> Response {
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

// Returns raw value of the first occurrence of `key` in a query string (no percent-decoding needed for integers).
fn query_param<'a>(q: &'a Option<String>, key: &str) -> Option<&'a str> {
    q.as_deref()?.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (k == key).then_some(v)
    })
}

fn parse_bounded(q: &Option<String>, key: &str, default: i64, min: i64, max: i64) -> Result<i64, Response> {
    match query_param(q, key) {
        None => Ok(default),
        Some(s) => match s.parse::<i64>() {
            Ok(v) if (min..=max).contains(&v) => Ok(v),
            _ => Err(unprocessable(key, &format!("The {key} must be an integer between {min} and {max}."))),
        },
    }
}

fn fib(n: u64) -> u64 {
    if n < 2 { n } else { fib(n - 1) + fib(n - 2) }
}

// Validated input from POST/PUT bodies; title is trimmed.
struct Input {
    title: Option<String>,
    completed: Option<bool>,
}

fn parse_input(body: &Bytes, require_title: bool) -> Result<Input, Response> {
    let v: Value = serde_json::from_slice(body).map_err(|_| unprocessable("body", "Invalid JSON body."))?;
    let obj = v.as_object().ok_or_else(|| unprocessable("body", "Body must be a JSON object."))?;
    let title = match obj.get("title") {
        None if require_title => return Err(unprocessable("title", "The title field is required.")),
        None => None,
        Some(Value::String(s)) => {
            let t = s.trim();
            let len = t.chars().count();
            if !(1..=200).contains(&len) {
                return Err(unprocessable("title", "The title must be between 1 and 200 characters."));
            }
            Some(t.to_owned())
        }
        Some(_) => return Err(unprocessable("title", "The title must be a string.")),
    };
    let completed = match obj.get("completed") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(unprocessable("completed", "The completed field must be a boolean.")),
    };
    Ok(Input { title, completed })
}


async fn fetch_todo(db: &SqlitePool, id: i64) -> Result<Option<Todo>, Response> {
    let row = sqlx::query("SELECT id, title, completed, created_at FROM todos WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await
        .map_err(internal)?;
    Ok(row.as_ref().map(row_to_todo))
}

async fn list_todos(State(db): State<SqlitePool>, RawQuery(q): RawQuery) -> Result<Response, Response> {
    let limit = parse_bounded(&q, "limit", 20, 1, 100)?;
    let offset = parse_bounded(&q, "offset", 0, 0, i64::MAX)?;
    let rows = sqlx::query("SELECT id, title, completed, created_at FROM todos ORDER BY id ASC LIMIT ? OFFSET ?")
        .bind(limit)
        .bind(offset)
        .fetch_all(&db)
        .await
        .map_err(internal)?;
    Ok(Json(rows.iter().map(row_to_todo).collect::<Vec<_>>()).into_response())
}

async fn create_todo(State(db): State<SqlitePool>, body: Bytes) -> Result<Response, Response> {
    let input = parse_input(&body, true)?;
    let row = sqlx::query(
        "INSERT INTO todos (title, completed, created_at) VALUES (?, ?, strftime('%Y-%m-%dT%H:%M:%SZ','now')) \
         RETURNING id, title, completed, created_at",
    )
    .bind(input.title.unwrap_or_default())
    .bind(input.completed.unwrap_or(false))
    .fetch_one(&db)
    .await
    .map_err(internal)?;
    Ok((StatusCode::CREATED, Json(row_to_todo(&row))).into_response())
}

async fn show_todo(State(db): State<SqlitePool>, Path(id): Path<String>) -> Result<Response, Response> {
    let id: i64 = id.parse().map_err(|_| not_found())?;
    let todo = fetch_todo(&db, id).await?.ok_or_else(not_found)?;
    Ok(Json(todo).into_response())
}

async fn update_todo(State(db): State<SqlitePool>, Path(id): Path<String>, body: Bytes) -> Result<Response, Response> {
    let id: i64 = id.parse().map_err(|_| not_found())?;
    let input = parse_input(&body, false)?;
    let row = sqlx::query(
        "UPDATE todos SET title = COALESCE(?, title), completed = COALESCE(?, completed) WHERE id = ? \
         RETURNING id, title, completed, created_at",
    )
    .bind(input.title)
    .bind(input.completed)
    .bind(id)
    .fetch_optional(&db)
    .await
    .map_err(internal)?
    .ok_or_else(not_found)?;
    Ok(Json(row_to_todo(&row)).into_response())
}

async fn delete_todo(State(db): State<SqlitePool>, Path(id): Path<String>) -> Result<Response, Response> {
    let id: i64 = id.parse().map_err(|_| not_found())?;
    let res = sqlx::query("DELETE FROM todos WHERE id = ?").bind(id).execute(&db).await.map_err(internal)?;
    if res.rows_affected() == 0 {
        return Err(not_found());
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn compute(RawQuery(q): RawQuery) -> Result<Response, Response> {
    let n = query_param(&q, "n")
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|n| *n <= 35)
        .ok_or_else(|| unprocessable("n", "The n parameter must be an integer between 0 and 35."))?;
    let result = tokio::task::spawn_blocking(move || fib(n)).await.unwrap_or(0);
    Ok(Json(json!({"n": n, "result": result})).into_response())
}

async fn json_items() -> Response {
    let items: Vec<Item> = (1..=100)
        .map(|i| Item { id: i, name: format!("item-{i}"), value: i as f64 * 1.5, tags: ["a", "b", "c"] })
        .collect();
    Json(items).into_response()
}

async fn hello() -> Response {
    ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], "Hello World").into_response()
}

#[tokio::main]
async fn main() {
    let db_path = concat!(env!("CARGO_MANIFEST_DIR"), "/database.sqlite");
    let opts = SqliteConnectOptions::from_str(&format!("sqlite://{db_path}"))
        .expect("valid sqlite url")
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal);
    let db = SqlitePoolOptions::new().max_connections(10).connect_with(opts).await.expect("open sqlite");
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS todos (\
            id INTEGER PRIMARY KEY AUTOINCREMENT, \
            title TEXT NOT NULL, \
            completed BOOLEAN NOT NULL DEFAULT 0, \
            created_at TEXT)",
    )
    .execute(&db)
    .await
    .expect("create table");

    let app = Router::new()
        .route("/api/hello", get(hello))
        .route("/api/todos", get(list_todos).post(create_todo))
        .route("/api/todos/{id}", get(show_todo).put(update_todo).delete(delete_todo))
        .route("/api/compute", get(compute))
        .route("/api/json", get(json_items))
        .with_state(db);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8002").await.unwrap();
    println!("listening on http://127.0.0.1:8002");
    axum::serve(listener, app).await.unwrap();
}
