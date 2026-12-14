use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "ai_configs")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub scope: String,
    pub user_id: Option<String>,
    pub base_url: String,
    pub api_key_encrypted: String,
    pub translate_model: String,
    pub lookup_model: Option<String>,
    pub target_lang: String,
    pub system_prompt: Option<String>,
    pub prompt_version: i32,
    pub updated_at: DateTimeUtc,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
