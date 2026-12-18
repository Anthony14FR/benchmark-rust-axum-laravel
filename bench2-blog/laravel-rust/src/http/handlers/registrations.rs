use laravel::hash::Password;
use laravel::http::Created;
use laravel::model::create;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::http::guards::issue_token;
use crate::models::User;

#[laravel::input]
#[validate(anyone)]
pub struct Register {
    #[validate(required, max_length(100))]
    name: String,
    #[transform(lowercase)]
    #[validate(required, email, unique(User::email))]
    email: String,
    #[validate(required, password)]
    password: Password,
}

pub async fn store(Valid(form): Valid<Register>) -> laravel::Result<Created<Value>> {
    let user = create!(User {
        name: &form.name,
        email: &form.email,
        password: &form.password,
    })
    .await?;

    let token = issue_token(&user).await?;

    Ok(Created(user_json(&user, Some(token))))
}

pub fn user_json(user: &User, token: Option<String>) -> Value {
    let mut value = json!({ "id": user.id, "name": user.name, "email": user.email });
    if let Some(token) = token {
        value["token"] = json!(token);
    }
    value
}
