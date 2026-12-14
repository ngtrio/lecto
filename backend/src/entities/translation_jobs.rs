use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "translation_jobs")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub book_id: String,
    pub requested_by: String,
    pub target_lang: String,
    pub profile_hash: String,
    pub status: String,
    pub total_chapters: i32,
    pub completed_chapters: i32,
    pub skipped_chapters_json: Json,
    pub failed_blocks_count: i32,
    pub estimated_tokens: i32,
    pub actual_input_tokens: i32,
    pub actual_output_tokens: i32,
    pub pause_reason: Option<String>,
    pub error_message: Option<String>,
    pub created_at: DateTimeUtc,
    pub updated_at: DateTimeUtc,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
