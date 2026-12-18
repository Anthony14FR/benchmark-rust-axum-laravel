use laravel::foundation::ApplicationBuilder;
use laravel::{Application, inertia, model};

use crate::http::middleware::{HandleInertiaRequests, example_middleware};
use laravel::prelude::*;
use serde_json::json;

use crate::models::User;
use crate::routes;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_schema(laravel::db::schema!("database/schema"))
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_routing(|routing, _| {
            routing
                .web(routes::web::routes)
                .api(routes::api::routes)
                .channels(routes::channels::routes)
                .health("/up");
        })
        .with_errors(|errors, _| {
            // Malformed JSON bodies are a 400 in the framework; the API contract wants a 422 with `errors`...
            errors.respond(|response, error, request| {
                if response.status() != StatusCode::BAD_REQUEST || !request.uri().path().starts_with("/api/") {
                    return response;
                }
                let message = laravel::errors::public_message(error);
                response
                    .with_body(Json(json!({ "message": message, "errors": { "body": [message] } })))
                    .with_status(StatusCode::UNPROCESSABLE_ENTITY)
            });
        })
        .with_middleware(|middleware, _| {
            middleware.web(|web| {
                web.append(inertia::middleware(HandleInertiaRequests))
                    .append(example_middleware);
            });
        })
}

pub fn create() -> Application {
    configure().create()
}
