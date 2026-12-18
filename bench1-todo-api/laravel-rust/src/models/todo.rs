use laravel::model::model;
use laravel::time::Timestamp;

#[model]
pub struct Todo {
    pub id: u64,
    pub title: String,
    #[default]
    pub completed: bool,
    pub created_at: Timestamp,
}
