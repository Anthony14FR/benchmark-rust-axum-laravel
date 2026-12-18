use laravel::model::update;
use laravel::queue::{Queueable, job};

use crate::models::Post;

#[derive(Queueable)]
pub struct CountPostWords {
    pub post_id: u64,
}

#[job]
impl CountPostWords {
    pub async fn handle(self) -> laravel::Result<()> {
        let Some(mut post) = Post::find(self.post_id).await? else {
            return Ok(());
        };

        let words = post.body.split_whitespace().count() as i64;
        update!(post { word_count: Some(words) }).await?;

        Ok(())
    }
}
