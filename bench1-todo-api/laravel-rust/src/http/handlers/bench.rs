use laravel::prelude::*;
use laravel::validation::invalid;
use serde::Serialize;

#[laravel::query]
pub struct ComputeQuery {
    pub n: Option<String>,
}

#[derive(Serialize)]
pub struct Computed {
    n: u64,
    result: u64,
}

#[derive(Serialize)]
pub struct Item {
    id: u32,
    name: String,
    value: f64,
    tags: [&'static str; 3],
}

fn fib(n: u64) -> u64 {
    if n < 2 { n } else { fib(n - 1) + fib(n - 2) }
}

pub async fn compute(Query(query): Query<ComputeQuery>) -> laravel::Result<Json<Computed>> {
    let n = match query.n.as_deref().map(str::parse::<u64>) {
        Some(Ok(n)) if n <= 35 => n,
        _ => invalid!(n => "The n field must be an integer between 0 and 35."),
    };

    Ok(Json(Computed { n, result: fib(n) }))
}

pub async fn json() -> Json<Vec<Item>> {
    Json(
        (1..=100)
            .map(|i| Item {
                id: i,
                name: format!("item-{i}"),
                value: f64::from(i) * 1.5,
                tags: ["a", "b", "c"],
            })
            .collect(),
    )
}
