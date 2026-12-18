use laravel::auth::policy;
use laravel::model::{BelongsTo, model};
use laravel::time::Timestamp;

use crate::models::{Post, User};

#[model]
pub struct Comment {
    pub id: u64,
    pub post_id: u64,
    pub user_id: u64,
    pub body: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub post: BelongsTo<Post>,
    #[belongs_to]
    pub user: BelongsTo<User>,
}

pub struct CommentPolicy;

#[policy]
impl CommentPolicy {
    pub fn delete(user: &User, comment: &Comment) -> bool {
        user.id == comment.user_id || user.id == comment.post.user_id
    }
}
