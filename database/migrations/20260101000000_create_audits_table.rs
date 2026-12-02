use laravel::db::Schema;

pub fn up(schema: &Schema) {
    schema.create("audits", |table| {
        table.uuid("id").primary();
        table.timestamp("created_at");
        table.text("auditable_table");
        table.text("auditable_id");
        table.text("action");
        table.json("before_content").nullable();
        table.json("after_content").nullable();
        table.text("updated_by_id").nullable();
        table.text("ip_address").nullable();
        table.text("url").nullable();
        table.text("user_agent").nullable();
        table.text("comment").nullable();
        table.index(&["auditable_table", "auditable_id"]);
        table.index(&["created_at"]);
    });
}

pub fn down(schema: &Schema) {
    schema.drop_if_exists("audits");
}
