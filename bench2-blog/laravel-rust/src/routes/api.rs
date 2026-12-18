use laravel::auth::Authenticate;
use laravel::prelude::*;
use serde_json::json;

use crate::http::guards::ApiTokens;
use crate::http::handlers::{comments, me, post_comments, posts, registrations, sessions, tags};

pub fn routes(route: &mut Router) {
    route.get("/hello", async || "Hello World");
    route.get("/version", async || Json(json!({ "laravel": laravel::VERSION })));

    route.post("/register", registrations::store);
    route.post("/login", sessions::store);
    route.get("/posts", posts::index);
    route.get("/tags", tags::index);

    route.middleware(Authenticate::via::<ApiTokens>().optional()).group(|route| {
        route.get("/posts/{post}", posts::show);
        route.get("/posts/{post}/comments", post_comments::index);
    });

    route.middleware(Authenticate::via::<ApiTokens>()).group(|route| {
        route.post("/logout", sessions::destroy);
        route.get("/me", me::show);
        route.post("/posts", posts::store);
        route.put("/posts/{post}", posts::update);
        route.delete("/posts/{post}", posts::destroy);
        route.post("/posts/{post}/comments", post_comments::store);
        route.delete("/comments/{comment}", comments::destroy);
    });
}
