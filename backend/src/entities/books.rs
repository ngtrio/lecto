use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "books")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    #[sea_orm(unique)]
    pub sha256: String,
    pub partial_md5: String,
    pub format: String,
    pub original_filename: String,
    pub file_size: i64,
    pub title: String,
    pub authors: String,
    pub language: String,
    pub description: String,
    pub publisher: String,
    pub isbn: String,
    pub cover_hash: Option<String>,
    pub toc_json: Json,
    pub chapter_count: i32,
    pub visibility: String,
    pub uploaded_by: String,
    pub created_at: DateTimeUtc,
    pub updated_at: DateTimeUtc,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
