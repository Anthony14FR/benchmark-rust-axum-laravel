use laravel::auth::RequestGuard;
use laravel::container::singleton;
use laravel::prelude::*;
use sha2::{Digest, Sha256};

use crate::models::{ApiToken, User};

#[singleton]
pub struct ApiTokens;

impl RequestGuard for ApiTokens {
    type User = User;

    async fn user(&self, request: &mut Request) -> laravel::Result<Option<User>> {
        let Some(token) = request.bearer_token() else {
            return Ok(None);
        };

        let token = ApiToken::query()
            .with(ApiToken::user)
            .filter(ApiToken::token.eq(hash_token(token)))
            .first()
            .await?;

        Ok(token.map(|token| (*token.user).clone()))
    }
}

pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Issues a new plain-text bearer token for the user; only its hash is stored.
pub async fn issue_token(user: &User) -> laravel::Result<String> {
    let token = laravel::str::random(48);

    laravel::model::create!(ApiToken { user: user, token: hash_token(&token) }).await?;

    Ok(token)
}
