mod common;

use axum::http::{Method, StatusCode};
use http_body_util::BodyExt;
use lecto_backend::config::AppConfig;
use lecto_backend::storage::{StorageService, StoredBlock};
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
    let book_id = up["results"][0]["id"].as_str().unwrap().to_string();
    let uploaded_detail = read_json(c.req(Method::GET, &format!("/api/v1/books/{book_id}"), &admin_cookie, None).await).await;
    assert_eq!(uploaded_detail["title"], "The Glass Meridian");
    assert!(uploaded_detail["cover_url"].as_str().is_some());
    assert!(uploaded_detail["file_size"].as_i64().unwrap() > 0);

    let dup = c.upload_epub(&admin_cookie, "meridian.epub", &en_epub).await;
    assert_eq!((&dup["results"][0]["duplicate"], &dup["results"][0]["id"]), (&json!(true), &json!(book_id)));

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
    let zh_book_id = up_zh["results"][0]["id"].as_str().unwrap().to_string();
    let wb_zh = read_json(c.req(Method::GET, &format!("/api/v1/admin/books/{zh_book_id}/translation-workbench"), &admin_cookie, None).await).await;
    assert_eq!(wb_zh["same_language"], true);

    // 6. listBooks returns all books by default (no pagination fields) and honors optional limit
    let all_books = read_json(c.req(Method::GET, "/api/v1/books", &member_cookie, None).await).await;
    assert_eq!(all_books["items"].as_array().unwrap().len(), 2);
    assert!(all_books.get("page").is_none() && all_books.get("total").is_none());
    assert!(all_books["items"][0].get("file_size").is_none(), "file_size belongs on detail DTO, not shelf summary");
    let limited = read_json(c.req(Method::GET, "/api/v1/books?limit=1", &member_cookie, None).await).await;
    assert_eq!(limited["items"].as_array().unwrap().len(), 1);

    // 7. Standard directory layout, metadata.opf update, cover replacement cleanup, and EPUB download
    let book_dir = c.data_dir().join("books/Clara Vance/The Glass Meridian");
    assert!(book_dir.join("The Glass Meridian.epub").exists());
    assert!(book_dir.join("metadata.opf").exists());
    assert!(book_dir.join("cover.png").exists());

    let patched = read_json(
        c.req(Method::PATCH, &format!("/api/v1/admin/books/{book_id}"), &admin_cookie, Some(json!({"publisher": "Solis Press"}))).await,
    )
    .await;
    assert_eq!(patched["ok"], true);
    let opf_xml = std::fs::read_to_string(book_dir.join("metadata.opf")).unwrap();
    assert!(opf_xml.contains("<dc:publisher>Solis Press</dc:publisher>"));
    assert!(!opf_xml.contains("lecto:"));

    let new_cover_bytes = b"\xff\xd8\xff\xe0replaced-jpeg-cover";
    let rep = c
        .multipart(Method::PUT, &format!("/api/v1/admin/books/{book_id}/cover"), &admin_cookie, ("file", "new.jpg", "image/jpeg"), new_cover_bytes)
        .await;
    assert_eq!(rep.status(), StatusCode::OK);
    assert!(book_dir.join("cover.jpg").exists());
    assert!(!book_dir.join("cover.png").exists(), "old cover with different extension must be deleted");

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

    // 9. Delete Chinese book & verify book folder + empty author folder removed
    let zh_dir = c.data_dir().join("books/林清远/冬日旅人笔记");
    assert!(zh_dir.join("冬日旅人笔记.epub").exists() && zh_dir.join("cover.png").exists());
    assert_eq!(c.req(Method::DELETE, &format!("/api/v1/admin/books/{zh_book_id}"), &admin_cookie, None).await.status(), StatusCode::OK);
    assert!(!zh_dir.exists() && !c.data_dir().join("books/林清远").exists());
}

#[tokio::test]
async fn storage_collision_rename_and_task_level_staging_archive() {
    let tmp = tempfile::tempdir().unwrap();
    let books_dir = tmp.path().join("books");
    let cfg = AppConfig::for_test_with_books_dir(tmp.path().to_path_buf(), books_dir.clone());
    let c = AppClient::with_config(tempfile::tempdir().unwrap(), cfg.clone()).await;

    let setup = c
        .req(Method::POST, "/api/v1/auth/setup", "", Some(json!({"username":"admin","display_name":"Admin","password":"password123"})))
        .await;
    let admin_cookie = extract_session_cookie(&setup);

    // 1. Title collision disambiguation: two different editions of same Author + Title -> `Title` and `Title (2)`
    let ed1 = build_multi_chapter_epub("The Glass Meridian", "Clara Vance", "en", &[("text/ch01.xhtml", "Chapter 1", &["First edition text."])]);
    let ed2 = build_multi_chapter_epub("The Glass Meridian", "Clara Vance", "en", &[("text/ch01.xhtml", "Chapter 1", &["Second revised edition text."])]);
    let id1 = c.upload_epub(&admin_cookie, "ed1.epub", &ed1).await["results"][0]["id"].as_str().unwrap().to_string();
    let id2 = c.upload_epub(&admin_cookie, "ed2.epub", &ed2).await["results"][0]["id"].as_str().unwrap().to_string();
    assert_ne!(id1, id2);
    assert!(books_dir.join("Clara Vance/The Glass Meridian/The Glass Meridian.epub").exists());
    assert!(books_dir.join("Clara Vance/The Glass Meridian (2)/The Glass Meridian.epub").exists());

    // Add a glossary term so `translations/zh-CN.json` exists inside `id1`'s folder before rename
    assert_eq!(
        c.req(Method::POST, &format!("/api/v1/books/{id1}/glossary"), &admin_cookie, Some(json!({"source_term":"Meridian","target_term":"子午线"}))).await.status(),
        StatusCode::OK
    );
    assert!(books_dir.join("Clara Vance/The Glass Meridian/translations/zh-CN.json").exists());

    // 2. Metadata rename moves directory (including `translations/zh-CN.json`)
    let renamed = c
        .req(Method::PATCH, &format!("/api/v1/admin/books/{id1}"), &admin_cookie, Some(json!({"title":"Meridian Reborn","authors":"Vance, Clara"})))
        .await;
    assert_eq!(renamed.status(), StatusCode::OK);
    assert!(!books_dir.join("Clara Vance/The Glass Meridian").exists());
    assert!(books_dir.join("Vance, Clara/Meridian Reborn/metadata.opf").exists());
    assert!(books_dir.join("Vance, Clara/Meridian Reborn/translations/zh-CN.json").exists());
    assert_eq!(c.req(Method::GET, &format!("/api/v1/books/{id1}/file"), &admin_cookie, None).await.status(), StatusCode::OK);
    let glossary = read_json(c.req(Method::GET, &format!("/api/v1/books/{id1}/glossary"), &admin_cookie, None).await).await;
    assert_eq!(glossary.as_array().unwrap().len(), 1);

    // 3. Local per-batch staging (`data/staging/`) + single task-end archive write + crash startup recovery
    let book2 = lecto_backend::library::load_book(&c.state.db, &id2).await.unwrap();
    let bref2 = book2.as_ref();
    let staged_file = tmp.path().join("staging").join(format!("{}_zh-CN.json", bref2.id));
    let archived_file = books_dir.join(bref2.storage_dir).join("translations/zh-CN.json");

    c.state.storage.upsert_chapter_blocks(
        bref2,
        "text/ch01.xhtml",
        "zh-CN",
        &[StoredBlock { i: 0, h: "deadbeefdeadbeef".into(), t: "第一章".into() }],
        false,
    ).await.unwrap();
    assert!(staged_file.exists() && !archived_file.exists(), "batch write must stay in local staging until job ends");
    let live = read_json(c.req(Method::GET, &format!("/api/v1/books/{id2}/chapters/translations?href=text/ch01.xhtml"), &admin_cookie, None).await).await;
    assert_eq!(live["blocks"].as_array().unwrap().len(), 1);

    c.state.storage.flush_translation_doc(bref2, "zh-CN").await.unwrap();
    assert!(!staged_file.exists() && archived_file.exists(), "job-end flush archives once to books/ and deletes staging");

    // Simulate power loss mid-job: leftover staging file is automatically archived into `books/` on startup
    c.state.storage.upsert_chapter_blocks(
        bref2,
        "text/ch01.xhtml",
        "zh-CN",
        &[StoredBlock { i: 1, h: "1111222233334444".into(), t: "断电前暂存段落".into() }],
        false,
    ).await.unwrap();
    assert!(staged_file.exists());
    let _rebooted = StorageService::init(&cfg).await.unwrap();
    assert!(!staged_file.exists());
    assert!(std::fs::read_to_string(&archived_file).unwrap().contains("断电前暂存段落"));
}
