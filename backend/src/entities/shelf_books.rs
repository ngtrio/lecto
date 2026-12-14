use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "shelf_books")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub shelf_id: String,
    #[sea_orm(primary_key, auto_increment = false)]
    pub book_id: String,
    pub added_at: DateTimeUtc,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
