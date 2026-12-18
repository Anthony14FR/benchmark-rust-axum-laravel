use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("todos", |table| {
            table.id();
            table.text("title");
            table.boolean("completed").default(false);
            table.timestamp("created_at").nullable();
        })
        .await
}
