use laravel::prelude::*;

use crate::http::handlers::pages;

pub fn routes(route: &mut Router) {
    route.get("/", pages::home);
    route.get("/posts/{slug}", pages::show);

    route.fallback(async || laravel::abort(404));
}
