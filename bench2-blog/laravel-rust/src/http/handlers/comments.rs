use laravel::http::NoContent;
use laravel::prelude::*;

use crate::models::{Comment, CommentPolicy, User};

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
) -> laravel::Result<NoContent> {
    let comment = Comment::query().with(Comment::post).find_or_fail(id).await?;

    user.authorize(CommentPolicy::delete, &comment).await?;

    comment.delete().await?;

    Ok(NoContent)
}
