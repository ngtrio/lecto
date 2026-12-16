mod common;

use axum::http::{Method, StatusCode};
use http_body_util::BodyExt;
use lecto_backend::storage::BlobKind;
use serde_json::json;

use common::{build_multi_chapter_epub, extract_session_cookie, read_json, read_text, AppClient};

#[tokio::test]
async fn m1_end_to_end_auth_admin_upload_cover_cleanup_and_library_isolation() {
    let c = AppClient::new().await;

    // 1. Fresh boot -> embedded SPA & needs_setup = true
    let resp = c.req(Method::GET, "/admin", "", None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(read_text(resp).await.contains("<div id=\"root\">"));

    let status = read_json(c.req(Method::GET, "/api/v1/auth/status", "", None).await).await;
    assert_eq!(status["needs_setup"], true);

    // 2. Setup first admin; repeat setup must fail 403
    let resp = c
        .req(Method::POST, "/api/v1/auth/setup", "", Some(json!({"username":"alex","display_name":"Alex","password":"password123"})))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let admin_cookie = extract_session_cookie(&resp);
    assert_eq!(read_json(resp).await["role"], "admin");

    let repeat = c
        .req(Method::POST, "/api/v1/auth/setup", "", Some(json!({"username":"evil","display_name":"Evil","password":"password123"})))
        .await;
    assert_eq!(repeat.status(), StatusCode::FORBIDDEN);

    // 3. Invite, check & accept -> member cookie; member forbidden on /admin/users
    let inv = read_json(c.req(Method::POST, "/api/v1/admin/invites", &admin_cookie, None).await).await;
    let inv_token = inv["token"].as_str().unwrap();
    assert_eq!(read_json(c.req(Method::GET, &format!("/api/v1/invites/{inv_token}"), "", None).await).await["valid"], true);

    let resp = c
        .req(
            Method::POST,
            &format!("/api/v1/invites/{inv_token}/accept"),
            "",
            Some(json!({"username":"lin","display_name":"Lin","password":"password456"})),
        )
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let member_cookie = extract_session_cookie(&resp);
    assert_eq!(read_json(c.req(Method::GET, &format!("/api/v1/invites/{inv_token}"), "", None).await).await["valid"], false);
    assert_eq!(c.req(Method::GET, "/api/v1/admin/users", &member_cookie, None).await.status(), StatusCode::FORBIDDEN);

    // 4. Upload English EPUB & verify SHA-256 deduplication
    let en_epub = build_multi_chapter_epub(
        "The Glass Meridian",
        "Clara Vance",
        "en",
        &[(
            "text/ch01.xhtml",
            "Chapter 1: Opening",
            &[
                "Before dawn broke over Solis Basin, the wind carried a faint mineral scent across the stone veranda.",
                "Mira rested her palm on the brass railing and watched Master Vaelen align the meridian lens.",
            ],
        )],
    );
    let up = c.upload_epub(&admin_cookie, "meridian.epub", &en_epub).await;
    assert_eq!(up["results"][0]["duplicate"], false);
    assert_eq!(up["results"][0]["book"]["title"], "The Glass Meridian");
    assert!(up["results"][0]["book"]["cover_url"].as_str().is_some());
    let book_id = up["results"][0]["book"]["id"].as_str().unwrap().to_string();

    let dup = c.upload_epub(&admin_cookie, "meridian.epub", &en_epub).await;
    assert_eq!((&dup["results"][0]["duplicate"], &dup["results"][0]["book"]["id"]), (&json!(true), &json!(book_id)));

    // 5. Upload Chinese EPUB with wrong OPF lang="en" -> workbench preflight detects zh same_language
    let zh_epub = build_multi_chapter_epub(
        "冬日旅人笔记",
        "林清远",
        "en",
        &[(
            "text/ch01.xhtml",
            "第一章",
            &[
                "清晨六点半的古道最安静，青石板上还浮着昨夜山岚凝成的一层薄润，每一步都能听见溪水在竹林深处转弯的声响。",
                "窗外雪落无声，案头台灯将旧地图照得一片暖黄，茶壶里的热水正轻轻冒着白气，让人只想安安静静地读完这一卷。",
            ],
        )],
    );
    let up_zh = c.upload_epub(&admin_cookie, "winter_notes.epub", &zh_epub).await;
    let zh_book_id = up_zh["results"][0]["book"]["id"].as_str().unwrap().to_string();
    let wb_zh = read_json(c.req(Method::GET, &format!("/api/v1/admin/books/{zh_book_id}/translation-workbench"), &admin_cookie, None).await).await;
    assert_eq!(wb_zh["same_language"], true);

    // 6. listBooks returns all books by default (no pagination fields) and honors optional limit
    let all_books = read_json(c.req(Method::GET, "/api/v1/books", &member_cookie, None).await).await;
    assert_eq!(all_books["items"].as_array().unwrap().len(), 2);
    assert!(all_books.get("page").is_none() && all_books.get("total").is_none());
    let limited = read_json(c.req(Method::GET, "/api/v1/books?limit=1", &member_cookie, None).await).await;
    assert_eq!(limited["items"].as_array().unwrap().len(), 1);

    // 7. Metadata update, cover replacement deletes old cover blob, and plain EPUB file download
    let patched = read_json(
        c.req(Method::PATCH, &format!("/api/v1/admin/books/{book_id}"), &admin_cookie, Some(json!({"publisher": "Solis Press"}))).await,
    )
    .await;
    assert_eq!(patched["id"], book_id);
    let old_cover: String = sqlx::query_scalar("SELECT cover_hash FROM books WHERE id = ?")
        .bind(&book_id)
        .fetch_one(&c.state.db)
        .await
        .unwrap();
    assert!(c.state.storage.path(BlobKind::Cover, &old_cover).exists());

    let new_cover_bytes = b"\x89PNG\r\n\x1a\nreplaced-cover-payload";
    let rep = c
        .multipart(Method::PUT, &format!("/api/v1/admin/books/{book_id}/cover"), &admin_cookie, ("file", "new.png", "image/png"), new_cover_bytes)
        .await;
    assert_eq!(rep.status(), StatusCode::OK);
    // Old cover is still referenced by zh_book_id (same sample PNG), so test replacing zh_book_id too or verify refcount drops to 0 on delete!
    let rep_zh = c
        .multipart(Method::PUT, &format!("/api/v1/admin/books/{zh_book_id}/cover"), &admin_cookie, ("file", "new2.png", "image/png"), b"\x89PNG\r\n\x1a\nsecond-cover")
        .await;
    assert_eq!(rep_zh.status(), StatusCode::OK);
    assert!(!c.state.storage.path(BlobKind::Cover, &old_cover).exists(), "unreferenced old cover blob must be deleted");

    let dl = c.req(Method::GET, &format!("/api/v1/books/{book_id}/file"), &member_cookie, None).await;
    assert_eq!(dl.status(), StatusCode::OK);
    assert_eq!(dl.into_body().collect().await.unwrap().to_bytes().as_ref(), en_epub.as_slice());

    // 8. Per-user reading state isolation
    assert_eq!(
        c.req(Method::PUT, &format!("/api/v1/books/{book_id}/state"), &member_cookie, Some(json!({"status": "reading", "total_progression": 0.42}))).await.status(),
        StatusCode::OK
    );

    let admin_view = read_json(c.req(Method::GET, &format!("/api/v1/books/{book_id}"), &admin_cookie, None).await).await;
    assert_eq!(admin_view["state"]["status"], "unread");

    let member_view = read_json(c.req(Method::GET, &format!("/api/v1/books/{book_id}"), &member_cookie, None).await).await;
    assert_eq!((&member_view["state"]["status"], &member_view["state"]["total_progression"]), (&json!("reading"), &json!(0.42)));

    // 9. Delete Chinese book & verify LocalFsStore book + cover blobs removed
    let (zh_sha, zh_cover): (String, String) = sqlx::query_as("SELECT sha256, cover_hash FROM books WHERE id = ?")
        .bind(&zh_book_id)
        .fetch_one(&c.state.db)
        .await
        .unwrap();
    let blob_path = c.state.storage.path(BlobKind::Book, &format!("{zh_sha}.epub"));
    let cover_path = c.state.storage.path(BlobKind::Cover, &zh_cover);
    assert!(blob_path.exists() && cover_path.exists());
    assert_eq!(c.req(Method::DELETE, &format!("/api/v1/admin/books/{zh_book_id}"), &admin_cookie, None).await.status(), StatusCode::OK);
    assert!(!blob_path.exists() && !cover_path.exists());
}
