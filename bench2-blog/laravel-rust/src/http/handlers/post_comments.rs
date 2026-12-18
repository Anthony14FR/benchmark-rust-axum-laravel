use laravel::http::Created;
use laravel::model::create;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::models::{Comment, Post, User};

#[laravel::input]
#[validate(authenticated)]
pub struct NewComment {
    #[validate(required, max_length(1000))]
    body: String,
}

pub async fn index(user: Option<Authenticated<User>>, post: Post) -> laravel::Result<Json<Vec<Value>>> {
    if !post.is_visible_to(user.as_deref()) {
        laravel::abort!(404);
    }

    let comments = post
        .comments()
        .with(Comment::user)
        .order_by(Comment::id)
        .get()
        .await?;

    Ok(Json(comments.iter().map(|comment| comment_json(comment, &comment.user)).collect()))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    post: Post,
    Valid(input): Valid<NewComment>,
) -> laravel::Result<Created<Value>> {
    if !post.is_published() {
        laravel::abort!(404);
    }

    let comment = create!(post.comments() { user: &user, body: &input.body }).await?;

    Ok(Created(comment_json(&comment, &user)))
}

fn comment_json(comment: &Comment, author: &User) -> Value {
    json!({
        "id": comment.id,
        "body": comment.body,
        "author": { "id": author.id, "name": author.name },
        "created_at": comment.created_at,
    })
}
