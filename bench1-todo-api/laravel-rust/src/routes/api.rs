use laravel::prelude::*;
use serde_json::json;

use crate::http::handlers::{bench, todos};

pub fn routes(route: &mut Router) {
    route.get("/hello", async || "Hello World");
    route.get("/version", async || Json(json!({ "laravel": laravel::VERSION })));

    route.get("/todos", todos::index);
    route.post("/todos", todos::store);
    route.get("/todos/{todo}", todos::show);
    route.put("/todos/{todo}", todos::update);
    route.delete("/todos/{todo}", todos::destroy);

    route.get("/compute", bench::compute);
    route.get("/json", bench::json);
}
