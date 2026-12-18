use std::convert::Infallible;
use std::str::FromStr;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{Method, Request, Response, StatusCode, header, server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteRow, SqliteSynchronous};
use sqlx::Row;
use tokio::net::TcpListener;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

type Res = Response<Full<Bytes>>;

#[derive(Serialize)]
struct Todo {
    id: i64,
    title: String,
    completed: bool,
    created_at: String,
}

#[derive(Serialize)]
struct Item {
    id: u32,
    name: String,
    value: f64,
    tags: [&'static str; 3],
}

macro_rules! cols { () => { "id, title, completed, created_at" }; }

fn row_todo(r: &SqliteRow) -> Todo {
    Todo { id: r.get(0), title: r.get(1), completed: r.get(2), created_at: r.get(3) }
}

fn json_res<T: Serialize>(status: StatusCode, v: &T) -> Res {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(serde_json::to_vec(v).unwrap())))
        .unwrap()
}

fn empty(status: StatusCode) -> Res {
    Response::builder().status(status).body(Full::new(Bytes::new())).unwrap()
}

fn not_found() -> Res {
    json_res(StatusCode::NOT_FOUND, &json!({"message": "Not found"}))
}

fn err422(field: &str, msg: &str) -> Res {
    json_res(StatusCode::UNPROCESSABLE_ENTITY, &json!({"message": msg, "errors": {field: [msg]}}))
}

fn server_error() -> Res {
    json_res(StatusCode::INTERNAL_SERVER_ERROR, &json!({"message": "Server error"}))
}

fn query_param<'a>(q: Option<&'a str>, key: &str) -> Option<&'a str> {
    q?.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (k == key).then_some(v)
    })
}

fn fib(n: u64) -> u64 {
    if n < 2 { n } else { fib(n - 1) + fib(n - 2) }
}

struct Input {
    title: Option<String>,
    completed: Option<bool>,
}

// Parses and validates a todo body; title required only when `create`.
async fn parse_input(req: Request<hyper::body::Incoming>, create: bool) -> Result<Input, Res> {
    let body = req.into_body().collect().await.map_err(|_| err422("body", "Invalid body."))?.to_bytes();
    let v: Value = serde_json::from_slice(&body).map_err(|_| err422("body", "Invalid JSON."))?;
    let obj = v.as_object().ok_or_else(|| err422("body", "Body must be a JSON object."))?;
    let title = match obj.get("title") {
        None | Some(Value::Null) if create => return Err(err422("title", "The title field is required.")),
        None => None,
        Some(Value::String(s)) => {
            let t = s.trim();
            let len = t.chars().count();
            if !(1..=200).contains(&len) {
                return Err(err422("title", "The title must be between 1 and 200 characters."));
            }
            Some(t.to_owned())
        }
        Some(_) => return Err(err422("title", "The title must be a string.")),
    };
    let completed = match obj.get("completed") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(err422("completed", "The completed field must be a boolean.")),
    };
    Ok(Input { title, completed })
}

async fn handle(req: Request<hyper::body::Incoming>, db: SqlitePool) -> Result<Res, Infallible> {
    let path = req.uri().path().to_owned();
    let method = req.method().clone();
    let res = match (&method, path.as_str()) {
        (&Method::GET, "/api/hello") => Response::builder()
            .header(header::CONTENT_TYPE, "text/plain")
            .body(Full::new(Bytes::from_static(b"Hello World")))
            .unwrap(),
        (&Method::GET, "/api/json") => {
            let items: Vec<Item> = (1..=100)
                .map(|i| Item { id: i, name: format!("item-{i}"), value: i as f64 * 1.5, tags: ["a", "b", "c"] })
                .collect();
            json_res(StatusCode::OK, &items)
        }
        (&Method::GET, "/api/compute") => {
            match query_param(req.uri().query(), "n").and_then(|s| s.parse::<u64>().ok()).filter(|n| *n <= 35) {
                Some(n) => json_res(StatusCode::OK, &json!({"n": n, "result": fib(n)})),
                None => err422("n", "The n parameter must be an integer between 0 and 35."),
            }
        }
        (&Method::GET, "/api/todos") => index(&req, &db).await,
        (&Method::POST, "/api/todos") => match parse_input(req, true).await {
            Err(r) => r,
            Ok(inp) => {
                let r = sqlx::query(concat!("INSERT INTO todos (title, completed, created_at) VALUES (?, ?, strftime('%Y-%m-%dT%H:%M:%SZ','now')) RETURNING ", cols!(), ""))
                .bind(inp.title.unwrap())
                .bind(inp.completed.unwrap_or(false))
                .fetch_one(&db)
                .await;
                match r {
                    Ok(row) => json_res(StatusCode::CREATED, &row_todo(&row)),
                    Err(_) => server_error(),
                }
            }
        },
        (m, p) if p.starts_with("/api/todos/") => {
            let Ok(id) = p["/api/todos/".len()..].parse::<i64>() else { return Ok(not_found()) };
            match *m {
                Method::GET => fetch(&db, id).await,
                Method::PUT => match parse_input(req, false).await {
                    Err(r) => r,
                    Ok(inp) => update(&db, id, inp).await,
                },
                Method::DELETE => match sqlx::query("DELETE FROM todos WHERE id = ?").bind(id).execute(&db).await {
                    Ok(r) if r.rows_affected() > 0 => empty(StatusCode::NO_CONTENT),
                    Ok(_) => not_found(),
                    Err(_) => server_error(),
                },
                _ => empty(StatusCode::METHOD_NOT_ALLOWED),
            }
        }
        _ => not_found(),
    };
    Ok(res)
}

async fn index(req: &Request<hyper::body::Incoming>, db: &SqlitePool) -> Res {
    let q = req.uri().query();
    let limit = match query_param(q, "limit") {
        None => 20,
        Some(s) => match s.parse::<i64>() {
            Ok(n) if (1..=100).contains(&n) => n,
            _ => return err422("limit", "The limit must be an integer between 1 and 100."),
        },
    };
    let offset = match query_param(q, "offset") {
        None => 0,
        Some(s) => match s.parse::<i64>() {
            Ok(n) if n >= 0 => n,
            _ => return err422("offset", "The offset must be an integer >= 0."),
        },
    };
    let rows = sqlx::query(concat!("SELECT ", cols!(), " FROM todos ORDER BY id ASC LIMIT ? OFFSET ?"))
        .bind(limit)
        .bind(offset)
        .fetch_all(db)
        .await;
    match rows {
        Ok(rows) => json_res(StatusCode::OK, &rows.iter().map(row_todo).collect::<Vec<_>>()),
        Err(_) => server_error(),
    }
}

async fn fetch(db: &SqlitePool, id: i64) -> Res {
    match sqlx::query(concat!("SELECT ", cols!(), " FROM todos WHERE id = ?")).bind(id).fetch_optional(db).await {
        Ok(Some(row)) => json_res(StatusCode::OK, &row_todo(&row)),
        Ok(None) => not_found(),
        Err(_) => server_error(),
    }
}

async fn update(db: &SqlitePool, id: i64, inp: Input) -> Res {
    let r = sqlx::query(concat!("UPDATE todos SET title = COALESCE(?, title), completed = COALESCE(?, completed) WHERE id = ? RETURNING ", cols!(), ""))
    .bind(inp.title)
    .bind(inp.completed)
    .bind(id)
    .fetch_optional(db)
    .await;
    match r {
        Ok(Some(row)) => json_res(StatusCode::OK, &row_todo(&row)),
        Ok(None) => not_found(),
        Err(_) => server_error(),
    }
}

#[tokio::main]
async fn main() {
    let path = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent()?.parent()?.parent().map(|d| d.join("todos.db")))
        .filter(|p| p.parent().is_some_and(|d| d.join("Cargo.toml").exists()))
        .unwrap_or_else(|| "todos.db".into());
    let opts = SqliteConnectOptions::from_str(&format!("sqlite://{}", path.display()))
        .unwrap()
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal);
    let db = SqlitePoolOptions::new().max_connections(10).connect_with(opts).await.unwrap();
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS todos (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, completed BOOLEAN NOT NULL DEFAULT 0, created_at TEXT)",
    )
    .execute(&db)
    .await
    .unwrap();

    let listener = TcpListener::bind("127.0.0.1:8001").await.unwrap();
    println!("listening on http://127.0.0.1:8001");
    loop {
        let Ok((stream, _)) = listener.accept().await else { continue };
        let _ = stream.set_nodelay(true);
        let db = db.clone();
        tokio::spawn(async move {
            let svc = service_fn(move |req| handle(req, db.clone()));
            let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), svc).await;
        });
    }
}
