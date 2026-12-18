use laravel::http::{Created, NoContent};
use laravel::model::create;
use laravel::prelude::*;
use laravel::validation::{Sometimes, invalid};
use serde_json::{Value, json};

use crate::jobs::CountPostWords;
use crate::models::{Post, PostPolicy, PostStatus, Tag, User, slugify};

#[laravel::query]
pub struct PostFilters {
    page: Option<String>,
    per_page: Option<String>,
    tag: Option<String>,
    author: Option<String>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct NewPost {
    #[validate(required, max_length(200))]
    title: String,
    #[validate(required, max_length(50000))]
    body: String,
    status: Option<PostStatus>,
    #[validate(max_items(10), each(required, max_length(30)))]
    tags: Option<Vec<String>>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct EditPost {
    #[validate(required, max_length(200))]
    title: Sometimes<String>,
    #[validate(required, max_length(50000))]
    body: Sometimes<String>,
    status: Sometimes<PostStatus>,
    #[validate(max_items(10), each(required, max_length(30)))]
    tags: Sometimes<Vec<String>>,
}

pub async fn index(Query(filters): Query<PostFilters>) -> laravel::Result<Json<Value>> {
    let page = parse_param(&filters.page, "page", 1, u64::MAX)?.unwrap_or(1);
    let per_page = parse_param(&filters.per_page, "per_page", 1, 50)?.unwrap_or(10);
    let author = parse_param(&filters.author, "author", 1, u64::MAX)?;

    let mut query = Post::query().filter(Post::status.eq(PostStatus::Published));
    if let Some(author) = author {
        query = query.filter(Post::user_id.eq(author));
    }
    if let Some(tag) = filters.tag.as_deref() {
        query = query.filter(Post::tags.exists_where(Tag::slug.eq(tag)));
    }

    let total = query.clone().count().await?;
    let posts = query
        .with((Post::user, Post::tags))
        .with_count(Post::comments)
        .order_by(Post::published_at.desc())
        .order_by(Post::id.desc())
        .for_page(page, per_page)
        .get()
        .await?;

    Ok(Json(json!({
        "data": posts.iter().map(post_json).collect::<Vec<_>>(),
        "meta": {
            "page": page,
            "per_page": per_page,
            "total": total,
            "last_page": total.div_ceil(per_page).max(1),
        },
    })))
}

pub async fn show(user: Option<Authenticated<User>>, post: Post) -> laravel::Result<Json<Value>> {
    if !post.is_visible_to(user.as_deref()) {
        laravel::abort!(404);
    }

    Ok(Json(post_json(&load(post.id).await?)))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(input): Valid<NewPost>,
) -> laravel::Result<Created<Value>> {
    let status = input.status.unwrap_or(PostStatus::Draft);
    let published_at = (status == PostStatus::Published).then(laravel::now);

    let post = create!(Post {
        user: &user,
        title: input.title.trim(),
        slug: unique_slug(&input.title).await?,
        body: &input.body,
        status: status,
        word_count: None::<i64>,
        published_at: published_at,
    })
    .await?;

    if let Some(tags) = &input.tags {
        sync_tags(&post, tags).await?;
    }
    if post.is_published() {
        CountPostWords { post_id: post.id }.dispatch().await?;
    }

    Ok(Created(post_json(&load(post.id).await?)))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    mut post: Post,
    Valid(input): Valid<EditPost>,
) -> laravel::Result<Json<Value>> {
    user.authorize(PostPolicy::update, &post).await?;

    let was_published = post.is_published();
    let body_changed = input.body.present().is_some_and(|body| *body != post.body);
    let status = input.status.present().copied().unwrap_or(post.status);
    let first_publish = status == PostStatus::Published && post.published_at.is_none();

    let mut changes = post.update();
    if let Some(title) = input.title.present() {
        changes = changes.title(title.trim());
    }
    if let Some(body) = input.body.present() {
        changes = changes.body(body);
    }
    changes = changes.status(status);
    if first_publish {
        changes = changes.published_at(laravel::now());
    }
    changes.await?;

    if let Some(tags) = input.tags.present() {
        sync_tags(&post, tags).await?;
    }

    let is_published = status == PostStatus::Published;
    if is_published && (!was_published || body_changed) {
        CountPostWords { post_id: post.id }.dispatch().await?;
    }

    Ok(Json(post_json(&load(post.id).await?)))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, post: Post) -> laravel::Result<NoContent> {
    user.authorize(PostPolicy::delete, &post).await?;

    post.delete().await?;

    Ok(NoContent)
}

pub fn post_json(post: &Post) -> Value {
    let mut tags: Vec<&str> = post.tags.iter().map(|tag| tag.name.as_str()).collect();
    tags.sort_unstable();

    json!({
        "id": post.id,
        "title": post.title,
        "slug": post.slug,
        "body": post.body,
        "status": post.status,
        "author": { "id": post.user.id, "name": post.user.name },
        "tags": tags,
        "comments_count": post.comments.count(),
        "word_count": post.word_count,
        "published_at": post.published_at,
        "created_at": post.created_at,
        "updated_at": post.updated_at,
    })
}

async fn load(id: u64) -> laravel::Result<Post> {
    Post::query()
        .with((Post::user, Post::tags))
        .with_count(Post::comments)
        .find_or_fail(id)
        .await
}

async fn unique_slug(title: &str) -> laravel::Result<String> {
    let mut base = slugify(title);
    if base.is_empty() {
        base = "post".to_string();
    }

    let mut slug = base.clone();
    let mut suffix = 2;
    while Post::first_where(Post::slug.eq(&slug)).await?.is_some() {
        slug = format!("{base}-{suffix}");
        suffix += 1;
    }

    Ok(slug)
}

async fn sync_tags(post: &Post, names: &[String]) -> laravel::Result<()> {
    let mut ids = Vec::new();
    for name in names {
        let name = name.trim().to_lowercase();
        let tag = match Tag::first_where(Tag::name.eq(&name)).await? {
            Some(tag) => tag,
            None => create!(Tag { slug: slugify(&name), name: &name }).await?,
        };
        if !ids.contains(&tag.id) {
            ids.push(tag.id);
        }
    }

    post.tags().sync(&ids).await?;

    Ok(())
}

/// Strictly parses an optional numeric query parameter, failing with a 422 on bad input...
fn parse_param(raw: &Option<String>, field: &str, min: u64, max: u64) -> laravel::Result<Option<u64>> {
    let Some(raw) = raw.as_deref() else {
        return Ok(None);
    };

    match raw.parse::<u64>() {
        Ok(value) if (min..=max).contains(&value) => Ok(Some(value)),
        _ => invalid!(field => format!("The {field} field is invalid.")),
    }
}
