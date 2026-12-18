use laravel::model::{BelongsToMany, model};

use crate::models::Post;

#[model]
pub struct Tag {
    pub id: u64,
    pub name: String,
    pub slug: String,

    #[belongs_to_many]
    pub posts: BelongsToMany<Post>,
}
