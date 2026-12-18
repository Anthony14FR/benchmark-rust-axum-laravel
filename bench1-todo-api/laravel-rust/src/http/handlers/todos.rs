use laravel::http::{Created, NoContent};
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::invalid;
use laravel::storage::Bytes;
use serde_json::Value;

use crate::models::Todo;

#[laravel::query]
pub struct Pagination {
    pub limit: Option<String>,
    pub offset: Option<String>,
}

// Raw body parsed by hand: framework input coerces types and answers 400 on bad JSON, spec wants 422.
struct TodoInput {
    title: Option<String>,
    completed: Option<bool>,
}

fn parse_body(body: &[u8]) -> laravel::Result<TodoInput> {
    let Ok(Value::Object(mut map)) = serde_json::from_slice::<Value>(&body) else {
        invalid!(body => "The request body must be a JSON object.");
    };
    let title = match map.remove("title") {
        None => None,
        Some(Value::String(title)) => Some(clean_title(&title)?),
        Some(_) => invalid!(title => "The title field must be a string."),
    };
    let completed = match map.remove("completed") {
        None => None,
        Some(Value::Bool(completed)) => Some(completed),
        Some(_) => invalid!(completed => "The completed field must be true or false."),
    };
    Ok(TodoInput { title, completed })
}

fn clean_title(title: &str) -> laravel::Result<String> {
    let title = title.trim();
    let len = title.chars().count();
    if len == 0 {
        invalid!(title => "The title field is required.");
    }
    if len > 200 {
        invalid!(title => "The title field must not be greater than 200 characters.");
    }
    Ok(title.to_owned())
}

pub async fn index(Query(page): Query<Pagination>) -> laravel::Result<Json<Vec<Todo>>> {
    let limit = match page.limit.as_deref() {
        None => 20,
        Some(raw) => match raw.parse::<u64>() {
            Ok(n) if (1..=100).contains(&n) => n,
            _ => invalid!(limit => "The limit field must be an integer between 1 and 100."),
        },
    };
    let offset = match page.offset.as_deref() {
        None => 0,
        Some(raw) => match raw.parse::<u64>() {
            Ok(n) => n,
            _ => invalid!(offset => "The offset field must be an integer of at least 0."),
        },
    };

    let todos = Todo::query()
        .order_by(Todo::id)
        .limit(limit)
        .offset(offset)
        .get()
        .await?;

    Ok(Json(todos))
}

pub async fn store(body: Bytes) -> laravel::Result<Created<Todo>> {
    let input = parse_body(&body)?;
    let Some(title) = input.title else {
        invalid!(title => "The title field is required.");
    };
    let todo = create!(Todo {
        title: title,
        completed: input.completed.unwrap_or(false),
    })
    .await?;

    Ok(Created(todo))
}

pub async fn show(todo: Todo) -> Json<Todo> {
    Json(todo)
}

pub async fn update(mut todo: Todo, body: Bytes) -> laravel::Result<Json<Todo>> {
    let input = parse_body(&body)?;
    match (input.title, input.completed) {
        (Some(title), Some(completed)) => update!(todo { title: title, completed: completed }).await?,
        (Some(title), None) => update!(todo { title: title }).await?,
        (None, Some(completed)) => update!(todo { completed: completed }).await?,
        (None, None) => {}
    }

    Ok(Json(todo))
}

pub async fn destroy(todo: Todo) -> laravel::Result<NoContent> {
    todo.delete().await?;

    Ok(NoContent)
}
