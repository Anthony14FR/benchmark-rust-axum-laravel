use laravel::prelude::*;
use serde_json::Value;

use crate::http::handlers::registrations::user_json;
use crate::models::User;

pub async fn show(Authenticated(user): Authenticated<User>) -> Json<Value> {
    Json(user_json(&user, None))
}
