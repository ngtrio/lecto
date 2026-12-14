use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // 1. users
        manager
            .create_table(
                Table::create()
                    .table(Users::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(Users::Id).string_len(36).not_null().primary_key())
                    .col(ColumnDef::new(Users::Username).string_len(64).not_null().unique_key())
                    .col(ColumnDef::new(Users::DisplayName).string_len(128).not_null())
                    .col(ColumnDef::new(Users::PasswordHash).text().not_null())
                    .col(ColumnDef::new(Users::Role).string_len(16).not_null().default("member"))
                    .col(ColumnDef::new(Users::IsActive).boolean().not_null().default(true))
                    .col(ColumnDef::new(Users::ReaderPrefsJson).json().not_null())
                    .col(ColumnDef::new(Users::CreatedAt).timestamp_with_time_zone().not_null())
                    .col(ColumnDef::new(Users::UpdatedAt).timestamp_with_time_zone().not_null())
                    .to_owned(),
            )
            .await?;

        // 2. sessions
        manager
            .create_table(
                Table::create()
                    .table(Sessions::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(Sessions::Id).string_len(36).not_null().primary_key())
                    .col(ColumnDef::new(Sessions::UserId).string_len(36).not_null())
                    .col(ColumnDef::new(Sessions::TokenHash).string_len(64).not_null().unique_key())
                    .col(ColumnDef::new(Sessions::ExpiresAt).timestamp_with_time_zone().not_null())
                    .col(ColumnDef::new(Sessions::CreatedAt).timestamp_with_time_zone().not_null())
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_sessions_user")
                            .from(Sessions::Table, Sessions::UserId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        // 3. invite_tokens
        manager
            .create_table(
                Table::create()
                    .table(InviteTokens::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(InviteTokens::Id).string_len(36).not_null().primary_key())
                    .col(ColumnDef::new(InviteTokens::TokenHash).string_len(64).not_null().unique_key())
                    .col(ColumnDef::new(InviteTokens::CreatedBy).string_len(36).not_null())
                    .col(ColumnDef::new(InviteTokens::UsedBy).string_len(36).null())
                    .col(ColumnDef::new(InviteTokens::ExpiresAt).timestamp_with_time_zone().not_null())
                    .col(ColumnDef::new(InviteTokens::CreatedAt).timestamp_with_time_zone().not_null())
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_invites_created_by")
                            .from(InviteTokens::Table, InviteTokens::CreatedBy)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_invites_used_by")
                            .from(InviteTokens::Table, InviteTokens::UsedBy)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::SetNull),
                    )
                    .to_owned(),
            )
            .await?;

        // 4. books (shared immutable library)
        manager
            .create_table(
                Table::create()
                    .table(Books::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(Books::Id).string_len(36).not_null().primary_key())
                    .col(ColumnDef::new(Books::Sha256).string_len(64).not_null().unique_key())
                    .col(ColumnDef::new(Books::PartialMd5).string_len(32).not_null())
                    .col(ColumnDef::new(Books::Format).string_len(16).not_null().default("epub"))
                    .col(ColumnDef::new(Books::OriginalFilename).text().not_null())
                    .col(ColumnDef::new(Books::FileSize).big_integer().not_null())
                    .col(ColumnDef::new(Books::Title).text().not_null())
                    .col(ColumnDef::new(Books::Authors).text().not_null().default(""))
                    .col(ColumnDef::new(Books::Language).string_len(32).not_null().default(""))
                    .col(ColumnDef::new(Books::Description).text().not_null().default(""))
                    .col(ColumnDef::new(Books::Publisher).text().not_null().default(""))
                    .col(ColumnDef::new(Books::Isbn).string_len(64).not_null().default(""))
                    .col(ColumnDef::new(Books::CoverHash).string_len(80).null())
                    .col(ColumnDef::new(Books::TocJson).json().not_null())
                    .col(ColumnDef::new(Books::ChapterCount).integer().not_null().default(0))
                    .col(ColumnDef::new(Books::Visibility).string_len(16).not_null().default("shared"))
                    .col(ColumnDef::new(Books::UploadedBy).string_len(36).not_null())
                    .col(ColumnDef::new(Books::CreatedAt).timestamp_with_time_zone().not_null())
                    .col(ColumnDef::new(Books::UpdatedAt).timestamp_with_time_zone().not_null())
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_books_uploaded_by")
                            .from(Books::Table, Books::UploadedBy)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Restrict),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name("idx_books_partial_md5")
                    .table(Books::Table)
                    .col(Books::PartialMd5)
                    .to_owned(),
            )
            .await?;

        // 5. tags & book_tags
        manager
            .create_table(
                Table::create()
                    .table(Tags::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(Tags::Id).string_len(36).not_null().primary_key())
                    .col(ColumnDef::new(Tags::Name).string_len(64).not_null().unique_key())
                    .col(ColumnDef::new(Tags::CreatedAt).timestamp_with_time_zone().not_null())
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table(BookTags::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(BookTags::BookId).string_len(36).not_null())
                    .col(ColumnDef::new(BookTags::TagId).string_len(36).not_null())
                    .primary_key(Index::create().col(BookTags::BookId).col(BookTags::TagId))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_book_tags_book")
                            .from(BookTags::Table, BookTags::BookId)
                            .to(Books::Table, Books::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_book_tags_tag")
                            .from(BookTags::Table, BookTags::TagId)
                            .to(Tags::Table, Tags::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        // 6. shelves & shelf_books (per-user personal shelves)
        manager
            .create_table(
                Table::create()
                    .table(Shelves::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(Shelves::Id).string_len(36).not_null().primary_key())
                    .col(ColumnDef::new(Shelves::UserId).string_len(36).not_null())
                    .col(ColumnDef::new(Shelves::Name).string_len(64).not_null())
                    .col(ColumnDef::new(Shelves::SortOrder).integer().not_null().default(0))
                    .col(ColumnDef::new(Shelves::CreatedAt).timestamp_with_time_zone().not_null())
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_shelves_user")
                            .from(Shelves::Table, Shelves::UserId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .unique()
                    .name("uq_shelves_user_name")
                    .table(Shelves::Table)
                    .col(Shelves::UserId)
                    .col(Shelves::Name)
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table(ShelfBooks::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(ShelfBooks::ShelfId).string_len(36).not_null())
                    .col(ColumnDef::new(ShelfBooks::BookId).string_len(36).not_null())
                    .col(ColumnDef::new(ShelfBooks::AddedAt).timestamp_with_time_zone().not_null())
                    .primary_key(Index::create().col(ShelfBooks::ShelfId).col(ShelfBooks::BookId))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_shelf_books_shelf")
                            .from(ShelfBooks::Table, ShelfBooks::ShelfId)
                            .to(Shelves::Table, Shelves::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_shelf_books_book")
                            .from(ShelfBooks::Table, ShelfBooks::BookId)
                            .to(Books::Table, Books::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        // 7. user_book_states (per-user reading state & locator)
        manager
            .create_table(
                Table::create()
                    .table(UserBookStates::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(UserBookStates::Id).string_len(36).not_null().primary_key())
                    .col(ColumnDef::new(UserBookStates::UserId).string_len(36).not_null())
                    .col(ColumnDef::new(UserBookStates::BookId).string_len(36).not_null())
                    .col(ColumnDef::new(UserBookStates::Status).string_len(16).not_null().default("unread"))
                    .col(ColumnDef::new(UserBookStates::LocatorCfi).text().null())
                    .col(ColumnDef::new(UserBookStates::SpineHref).text().null())
                    .col(ColumnDef::new(UserBookStates::Progression).double().not_null().default(0.0))
                    .col(ColumnDef::new(UserBookStates::TotalProgression).double().not_null().default(0.0))
                    .col(ColumnDef::new(UserBookStates::BilingualMode).string_len(16).not_null().default("original"))
                    .col(ColumnDef::new(UserBookStates::StartedAt).timestamp_with_time_zone().null())
                    .col(ColumnDef::new(UserBookStates::FinishedAt).timestamp_with_time_zone().null())
                    .col(ColumnDef::new(UserBookStates::LastReadAt).timestamp_with_time_zone().null())
                    .col(ColumnDef::new(UserBookStates::UpdatedAt).timestamp_with_time_zone().not_null())
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_ubs_user")
                            .from(UserBookStates::Table, UserBookStates::UserId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_ubs_book")
                            .from(UserBookStates::Table, UserBookStates::BookId)
                            .to(Books::Table, Books::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .unique()
                    .name("uq_ubs_user_book")
                    .table(UserBookStates::Table)
                    .col(UserBookStates::UserId)
                    .col(UserBookStates::BookId)
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name("idx_ubs_user_last_read")
                    .table(UserBookStates::Table)
                    .col(UserBookStates::UserId)
                    .col(UserBookStates::LastReadAt)
                    .to_owned(),
            )
            .await?;

        // 8. highlights
        manager
            .create_table(
                Table::create()
                    .table(Highlights::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(Highlights::Id).string_len(36).not_null().primary_key())
                    .col(ColumnDef::new(Highlights::UserId).string_len(36).not_null())
                    .col(ColumnDef::new(Highlights::BookId).string_len(36).not_null())
                    .col(ColumnDef::new(Highlights::SpineHref).text().not_null())
                    .col(ColumnDef::new(Highlights::ChapterTitle).text().not_null().default(""))
                    .col(ColumnDef::new(Highlights::Cfi).text().not_null())
                    .col(ColumnDef::new(Highlights::BlockIndex).integer().null())
                    .col(ColumnDef::new(Highlights::QuotedText).text().not_null())
                    .col(ColumnDef::new(Highlights::PrefixContext).text().not_null().default(""))
                    .col(ColumnDef::new(Highlights::SuffixContext).text().not_null().default(""))
                    .col(ColumnDef::new(Highlights::Color).string_len(16).not_null().default("yellow"))
                    .col(ColumnDef::new(Highlights::Note).text().not_null().default(""))
                    .col(ColumnDef::new(Highlights::CreatedAt).timestamp_with_time_zone().not_null())
                    .col(ColumnDef::new(Highlights::UpdatedAt).timestamp_with_time_zone().not_null())
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_highlights_user")
                            .from(Highlights::Table, Highlights::UserId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_highlights_book")
                            .from(Highlights::Table, Highlights::BookId)
                            .to(Books::Table, Books::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name("idx_highlights_user_book")
                    .table(Highlights::Table)
                    .col(Highlights::UserId)
                    .col(Highlights::BookId)
                    .to_owned(),
            )
            .await?;

        // 9. ai_configs
        manager
            .create_table(
                Table::create()
                    .table(AiConfigs::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(AiConfigs::Id).string_len(36).not_null().primary_key())
                    .col(ColumnDef::new(AiConfigs::Scope).string_len(16).not_null())
                    .col(ColumnDef::new(AiConfigs::UserId).string_len(36).null().unique_key())
                    .col(ColumnDef::new(AiConfigs::BaseUrl).text().not_null())
                    .col(ColumnDef::new(AiConfigs::ApiKeyEncrypted).text().not_null())
                    .col(ColumnDef::new(AiConfigs::TranslateModel).string_len(128).not_null())
                    .col(ColumnDef::new(AiConfigs::LookupModel).string_len(128).null())
                    .col(ColumnDef::new(AiConfigs::TargetLang).string_len(32).not_null().default("zh-CN"))
                    .col(ColumnDef::new(AiConfigs::SystemPrompt).text().null())
                    .col(ColumnDef::new(AiConfigs::PromptVersion).integer().not_null().default(1))
                    .col(ColumnDef::new(AiConfigs::UpdatedAt).timestamp_with_time_zone().not_null())
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_ai_configs_user")
                            .from(AiConfigs::Table, AiConfigs::UserId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        // 10. book_glossaries (3-state: proposed | confirmed | locked)
        manager
            .create_table(
                Table::create()
                    .table(BookGlossaries::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(BookGlossaries::Id).string_len(36).not_null().primary_key())
                    .col(ColumnDef::new(BookGlossaries::BookId).string_len(36).not_null())
                    .col(ColumnDef::new(BookGlossaries::SourceTerm).string_len(256).not_null())
                    .col(ColumnDef::new(BookGlossaries::TargetTerm).string_len(256).not_null())
                    .col(ColumnDef::new(BookGlossaries::Note).text().not_null().default(""))
                    .col(ColumnDef::new(BookGlossaries::Status).string_len(16).not_null().default("confirmed"))
                    .col(ColumnDef::new(BookGlossaries::UpdatedBy).string_len(36).not_null())
                    .col(ColumnDef::new(BookGlossaries::UpdatedAt).timestamp_with_time_zone().not_null())
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_glossaries_book")
                            .from(BookGlossaries::Table, BookGlossaries::BookId)
                            .to(Books::Table, Books::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_glossaries_user")
                            .from(BookGlossaries::Table, BookGlossaries::UpdatedBy)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Restrict),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .unique()
                    .name("uq_book_glossary_term")
                    .table(BookGlossaries::Table)
                    .col(BookGlossaries::BookId)
                    .col(BookGlossaries::SourceTerm)
                    .to_owned(),
            )
            .await?;

        // 11. chapter_translations (shared cross-user cache)
        manager
            .create_table(
                Table::create()
                    .table(ChapterTranslations::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(ChapterTranslations::Id).string_len(36).not_null().primary_key())
                    .col(ColumnDef::new(ChapterTranslations::BookId).string_len(36).not_null())
                    .col(ColumnDef::new(ChapterTranslations::SpineHref).string_len(512).not_null())
                    .col(ColumnDef::new(ChapterTranslations::TargetLang).string_len(32).not_null())
                    .col(ColumnDef::new(ChapterTranslations::ProfileHash).string_len(32).not_null())
                    .col(ColumnDef::new(ChapterTranslations::BlockIndex).integer().not_null())
                    .col(ColumnDef::new(ChapterTranslations::SourceHash).string_len(32).not_null())
                    .col(ColumnDef::new(ChapterTranslations::TranslatedText).text().not_null())
                    .col(ColumnDef::new(ChapterTranslations::CreatedAt).timestamp_with_time_zone().not_null())
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_translations_book")
                            .from(ChapterTranslations::Table, ChapterTranslations::BookId)
                            .to(Books::Table, Books::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .unique()
                    .name("uq_chapter_translation_block")
                    .table(ChapterTranslations::Table)
                    .col(ChapterTranslations::BookId)
                    .col(ChapterTranslations::SpineHref)
                    .col(ChapterTranslations::TargetLang)
                    .col(ChapterTranslations::ProfileHash)
                    .col(ChapterTranslations::BlockIndex)
                    .col(ChapterTranslations::SourceHash)
                    .to_owned(),
            )
            .await?;

        // 12. translation_jobs (admin background whole-book translation)
        manager
            .create_table(
                Table::create()
                    .table(TranslationJobs::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(TranslationJobs::Id).string_len(36).not_null().primary_key())
                    .col(ColumnDef::new(TranslationJobs::BookId).string_len(36).not_null())
                    .col(ColumnDef::new(TranslationJobs::RequestedBy).string_len(36).not_null())
                    .col(ColumnDef::new(TranslationJobs::TargetLang).string_len(32).not_null())
                    .col(ColumnDef::new(TranslationJobs::ProfileHash).string_len(32).not_null())
                    .col(ColumnDef::new(TranslationJobs::Status).string_len(32).not_null().default("queued"))
                    .col(ColumnDef::new(TranslationJobs::TotalChapters).integer().not_null().default(0))
                    .col(ColumnDef::new(TranslationJobs::CompletedChapters).integer().not_null().default(0))
                    .col(ColumnDef::new(TranslationJobs::SkippedChaptersJson).json().not_null())
                    .col(ColumnDef::new(TranslationJobs::FailedBlocksCount).integer().not_null().default(0))
                    .col(ColumnDef::new(TranslationJobs::EstimatedTokens).integer().not_null().default(0))
                    .col(ColumnDef::new(TranslationJobs::ActualInputTokens).integer().not_null().default(0))
                    .col(ColumnDef::new(TranslationJobs::ActualOutputTokens).integer().not_null().default(0))
                    .col(ColumnDef::new(TranslationJobs::PauseReason).text().null())
                    .col(ColumnDef::new(TranslationJobs::ErrorMessage).text().null())
                    .col(ColumnDef::new(TranslationJobs::CreatedAt).timestamp_with_time_zone().not_null())
                    .col(ColumnDef::new(TranslationJobs::UpdatedAt).timestamp_with_time_zone().not_null())
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_jobs_book")
                            .from(TranslationJobs::Table, TranslationJobs::BookId)
                            .to(Books::Table, Books::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_jobs_user")
                            .from(TranslationJobs::Table, TranslationJobs::RequestedBy)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Restrict),
                    )
                    .to_owned(),
            )
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for tbl in [
            TranslationJobs::Table.into_iden(),
            ChapterTranslations::Table.into_iden(),
            BookGlossaries::Table.into_iden(),
            AiConfigs::Table.into_iden(),
            Highlights::Table.into_iden(),
            UserBookStates::Table.into_iden(),
            ShelfBooks::Table.into_iden(),
            Shelves::Table.into_iden(),
            BookTags::Table.into_iden(),
            Tags::Table.into_iden(),
            Books::Table.into_iden(),
            InviteTokens::Table.into_iden(),
            Sessions::Table.into_iden(),
            Users::Table.into_iden(),
        ] {
            manager.drop_table(Table::drop().table(tbl).if_exists().to_owned()).await?;
        }
        Ok(())
    }
}

#[derive(DeriveIden)]
enum Users {
    Table,
    Id,
    Username,
    DisplayName,
    PasswordHash,
    Role,
    IsActive,
    ReaderPrefsJson,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum Sessions {
    Table,
    Id,
    UserId,
    TokenHash,
    ExpiresAt,
    CreatedAt,
}

#[derive(DeriveIden)]
enum InviteTokens {
    Table,
    Id,
    TokenHash,
    CreatedBy,
    UsedBy,
    ExpiresAt,
    CreatedAt,
}

#[derive(DeriveIden)]
enum Books {
    Table,
    Id,
    Sha256,
    PartialMd5,
    Format,
    OriginalFilename,
    FileSize,
    Title,
    Authors,
    Language,
    Description,
    Publisher,
    Isbn,
    CoverHash,
    TocJson,
    ChapterCount,
    Visibility,
    UploadedBy,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum Tags {
    Table,
    Id,
    Name,
    CreatedAt,
}

#[derive(DeriveIden)]
enum BookTags {
    Table,
    BookId,
    TagId,
}

#[derive(DeriveIden)]
enum Shelves {
    Table,
    Id,
    UserId,
    Name,
    SortOrder,
    CreatedAt,
}

#[derive(DeriveIden)]
enum ShelfBooks {
    Table,
    ShelfId,
    BookId,
    AddedAt,
}

#[derive(DeriveIden)]
enum UserBookStates {
    Table,
    Id,
    UserId,
    BookId,
    Status,
    LocatorCfi,
    SpineHref,
    Progression,
    TotalProgression,
    BilingualMode,
    StartedAt,
    FinishedAt,
    LastReadAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum Highlights {
    Table,
    Id,
    UserId,
    BookId,
    SpineHref,
    ChapterTitle,
    Cfi,
    BlockIndex,
    QuotedText,
    PrefixContext,
    SuffixContext,
    Color,
    Note,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum AiConfigs {
    Table,
    Id,
    Scope,
    UserId,
    BaseUrl,
    ApiKeyEncrypted,
    TranslateModel,
    LookupModel,
    TargetLang,
    SystemPrompt,
    PromptVersion,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum BookGlossaries {
    Table,
    Id,
    BookId,
    SourceTerm,
    TargetTerm,
    Note,
    Status,
    UpdatedBy,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum ChapterTranslations {
    Table,
    Id,
    BookId,
    SpineHref,
    TargetLang,
    ProfileHash,
    BlockIndex,
    SourceHash,
    TranslatedText,
    CreatedAt,
}

#[derive(DeriveIden)]
enum TranslationJobs {
    Table,
    Id,
    BookId,
    RequestedBy,
    TargetLang,
    ProfileHash,
    Status,
    TotalChapters,
    CompletedChapters,
    SkippedChaptersJson,
    FailedBlocksCount,
    EstimatedTokens,
    ActualInputTokens,
    ActualOutputTokens,
    PauseReason,
    ErrorMessage,
    CreatedAt,
    UpdatedAt,
}
