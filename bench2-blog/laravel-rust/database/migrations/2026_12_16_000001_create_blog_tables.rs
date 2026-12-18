use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("api_tokens", |table| {
            table.id();
            table.foreign_id("user_id").constrained().cascade_on_delete();
            table.string("token").unique();
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("posts", |table| {
            table.id();
            table.foreign_id("user_id").constrained().cascade_on_delete();
            table.string("title");
            table.string("slug").unique();
            table.text("body");
            table.string("status").default("draft");
            table.integer("word_count").nullable();
            table.timestamp("published_at").nullable();
            table.timestamps();

            table.index(["status", "published_at"]);
        })
        .await?;

    tx.schema()
        .create("comments", |table| {
            table.id();
            table.foreign_id("post_id").constrained().cascade_on_delete();
            table.foreign_id("user_id").constrained().cascade_on_delete();
            table.text("body");
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("tags", |table| {
            table.id();
            table.string("name").unique();
            table.string("slug");
            table.index(["slug"]);
        })
        .await?;

    tx.schema()
        .create("post_tag", |table| {
            table.foreign_id("post_id").constrained().cascade_on_delete();
            table.foreign_id("tag_id").constrained().cascade_on_delete();
            table.unique(["post_id", "tag_id"]);
        })
        .await
}
