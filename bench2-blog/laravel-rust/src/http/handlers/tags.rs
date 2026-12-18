use laravel::prelude::*;
use serde_json::{Value, json};

use crate::models::{Post, PostStatus, Tag};

pub async fn index() -> laravel::Result<Json<Vec<Value>>> {
    let published = Post::status.eq(PostStatus::Published);

    let tags = Tag::query()
        .filter(Tag::posts.exists_where(published.clone()))
        .with_count_where(Tag::posts, published)
        .order_by(Tag::name)
        .get()
        .await?;

    Ok(Json(
        tags.iter()
            .map(|tag| json!({ "name": tag.name, "slug": tag.slug, "posts_count": tag.posts.count() }))
            .collect(),
    ))
}
