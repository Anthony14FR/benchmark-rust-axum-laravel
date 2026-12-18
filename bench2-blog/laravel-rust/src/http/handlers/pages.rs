use laravel::prelude::*;
use laravel::view::View;

use crate::models::{Comment, Post, PostStatus};

pub async fn home() -> laravel::Result<View> {
    let posts = Post::query()
        .with(Post::user)
        .filter(Post::status.eq(PostStatus::Published))
        .order_by(Post::published_at.desc())
        .order_by(Post::id.desc())
        .limit(10)
        .get()
        .await?;

    Ok(view("home", data! { posts }))
}

pub async fn show(Params(slug): Params<String>) -> laravel::Result<View> {
    let post = Post::query()
        .with(Post::user)
        .filter(Post::slug.eq(&slug) & Post::status.eq(PostStatus::Published))
        .first_or_fail()
        .await?;

    let comments = post
        .comments()
        .with(Comment::user)
        .order_by(Comment::id)
        .get()
        .await?;

    Ok(view("post", data! { post, comments }))
}
