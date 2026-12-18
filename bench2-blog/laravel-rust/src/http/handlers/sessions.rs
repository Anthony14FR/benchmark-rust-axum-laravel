use laravel::hash;
use laravel::hash::Password;
use laravel::http::NoContent;
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::validation::invalid;
use serde_json::Value;

use crate::http::guards::{hash_token, issue_token};
use crate::http::handlers::registrations::user_json;
use crate::models::{ApiToken, User};

#[laravel::input]
#[validate(anyone)]
pub struct Login {
    #[transform(lowercase)]
    #[validate(required)]
    email: String,
    #[validate(required)]
    password: Password,
}

pub async fn store(Valid(form): Valid<Login>) -> laravel::Result<Json<Value>> {
    let key = format!("login:{}", form.email);
    rate_limit::attempt(&key, Limit::per_minute(5)).await??;

    let user = User::first_where(User::email.eq(&form.email)).await?;
    let Some(user) = verified(user, &form.password).await else {
        invalid!(email => "These credentials do not match our records.");
    };

    rate_limit::clear(&key).await?;
    let token = issue_token(&user).await?;

    Ok(Json(user_json(&user, Some(token))))
}

pub async fn destroy(_user: Authenticated<User>, request: Request) -> laravel::Result<NoContent> {
    if let Some(token) = request.bearer_token() {
        ApiToken::query()
            .filter(ApiToken::token.eq(hash_token(token)))
            .delete()
            .await?;
    }

    Ok(NoContent)
}

/// Request guards can't use `Auth::validate`, so verify the hash directly (returns None on mismatch)...
async fn verified(user: Option<User>, password: &Password) -> Option<User> {
    let user = user?;
    hash::check(password, &user.password).await.then_some(user)
}
