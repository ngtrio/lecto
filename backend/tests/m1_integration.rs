use std::io::{Cursor, Write};
use std::sync::Arc;

use axum::body::Body;
use axum::http::header::{CONTENT_TYPE, COOKIE, RANGE, SET_COOKIE};
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use lecto_backend::build_router;
use lecto_backend::config::AppConfig;
use lecto_backend::db::init_db;
use lecto_backend::state::AppState;
use lecto_backend::storage::{BlobKind, BlobStore, MemoryStore};
use serde_json::{json, Value};
use tower::ServiceExt;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

fn build_sample_epub(title: &str, author: &str, opf_lang: &str, body_p1: &str, body_p2: &str) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);

        zip.start_file("mimetype", opts).unwrap();
        zip.write_all(b"application/epub+zip").unwrap();

        zip.start_file("META-INF/container.xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
            <container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
              <rootfiles>
                <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
              </rootfiles>
            </container>"#,
        )
        .unwrap();

        let opf = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <package xmlns="http://www.idpf.org/2007/opf" version="3.0">
              <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
                <dc:title>{title}</dc:title>
                <dc:creator>{author}</dc:creator>
                <dc:language>{opf_lang}</dc:language>
                <dc:publisher>Lecto Test Press</dc:publisher>
                <dc:description>A test book for integration testing.</dc:description>
              </metadata>
              <manifest>
                <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
                <item id="cover-img" href="images/cover.png" media-type="image/png" properties="cover-image"/>
                <item id="cover-page" href="cover.xhtml" media-type="application/xhtml+xml"/>
                <item id="ch1" href="text/ch01.xhtml" media-type="application/xhtml+xml"/>
              </manifest>
              <spine>
                <itemref idref="cover-page"/>
                <itemref idref="ch1"/>
              </spine>
            </package>"#
        );
        zip.start_file("OEBPS/content.opf", opts).unwrap();
        zip.write_all(opf.as_bytes()).unwrap();

        zip.start_file("OEBPS/nav.xhtml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="utf-8"?>
            <html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
              <body>
                <nav epub:type="toc">
                  <ol>
                    <li><a href="cover.xhtml">Cover</a></li>
                    <li><a href="text/ch01.xhtml">Chapter 1: Opening</a></li>
                  </ol>
                </nav>
              </body>
            </html>"#,
        )
        .unwrap();

        // 1x1 PNG bytes
        zip.start_file("OEBPS/images/cover.png", opts).unwrap();
        zip.write_all(&[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R',
        ])
        .unwrap();

        zip.start_file("OEBPS/cover.xhtml", opts).unwrap();
        zip.write_all(
            br#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
              <body epub:type="cover"><img src="images/cover.png" alt="cover"/></body>
            </html>"#,
        )
        .unwrap();

        let ch1 = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <html xmlns="http://www.w3.org/1999/xhtml">
              <body>
                <h1>Chapter 1</h1>
                <p>{body_p1}</p>
                <p>{body_p2}</p>
              </body>
            </html>"#
        );
        zip.start_file("OEBPS/text/ch01.xhtml", opts).unwrap();
        zip.write_all(ch1.as_bytes()).unwrap();

        zip.finish().unwrap();
    }
    cursor.into_inner()
}

fn build_multipart_body(boundary: &str, field_name: &str, filename: &str, content_type: &str, data: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    write!(
        body,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"{field_name}\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
    )
    .unwrap();
    body.extend_from_slice(data);
    write!(body, "\r\n--{boundary}--\r\n").unwrap();
    body
}

async fn read_json(resp: axum::response::Response) -> Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

fn extract_session_cookie(resp: &axum::response::Response) -> String {
    resp.headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|s| s.starts_with("lecto_session="))
        .expect("expected lecto_session Set-Cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn m1_end_to_end_auth_admin_upload_preflight_and_library_isolation() {
    let tmp = tempfile::tempdir().unwrap();
    let db = init_db("sqlite::memory:").await.unwrap();
    let storage = Arc::new(MemoryStore::default());
    let config = AppConfig::for_test(tmp.path().to_path_buf(), "sqlite::memory:".to_string());
    let app = build_router(AppState::new(db, storage.clone(), config));

    // 1. Fresh boot -> needs_setup = true, OpenAPI JSON & embedded SPA work
    let resp = app
        .clone()
        .oneshot(Request::get("/api/v1/openapi.json").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let openapi_doc = read_json(resp).await;
    assert_eq!(openapi_doc["info"]["title"], "Lecto API");

    let resp = app
        .clone()
        .oneshot(Request::get("/admin").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let spa_html = String::from_utf8(resp.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(spa_html.contains("<div id=\"root\">"));

    let resp = app
        .clone()
        .oneshot(Request::get("/api/v1/auth/status").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let st = read_json(resp).await;
    assert_eq!(st["needs_setup"], true);

    // 2. Setup first admin
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/setup")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "username": "alex",
                        "display_name": "Alex",
                        "password": "password123"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let admin_cookie = extract_session_cookie(&resp);
    let admin_dto = read_json(resp).await;
    assert_eq!(admin_dto["role"], "admin");

    // Second setup attempt must fail with 403
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/setup")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"username":"evil","display_name":"Evil","password":"password123"})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // 3. Admin creates invite link, member joins
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/invites")
                .header(COOKIE, &admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let inv = read_json(resp).await;
    let inv_token = inv["token"].as_str().unwrap().to_string();

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/invites/{inv_token}/accept"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "username": "lin",
                        "display_name": "Lin",
                        "password": "password456"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let member_cookie = extract_session_cookie(&resp);

    // 4. Member is strictly forbidden from admin endpoints
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/v1/admin/users")
                .header(COOKIE, &member_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // 5. Admin uploads English EPUB
    let en_epub = build_sample_epub(
        "The Glass Meridian",
        "Clara Vance",
        "en",
        "Before dawn broke over Solis Basin, the wind carried a faint mineral scent across the stone veranda, as though the desert itself were exhaling centuries of quiet salt.",
        "Mira rested her palm on the brass railing and watched Master Vaelen align the meridian lens toward the pale northern ridge with deliberate grace.",
    );
    let boundary = "----LectoTestBoundary";
    let mp = build_multipart_body(
        boundary,
        "files",
        "meridian.epub",
        "application/epub+zip",
        &en_epub,
    );
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/books/upload")
                .header(COOKIE, &admin_cookie)
                .header(CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
                .body(Body::from(mp.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let up = read_json(resp).await;
    assert_eq!(up["results"][0]["duplicate"], false);
    assert_eq!(up["results"][0]["book"]["title"], "The Glass Meridian");
    assert_eq!(up["results"][0]["book"]["has_cover"], true);
    assert_eq!(up["results"][0]["preflight"]["detected_language"], "en");
    assert_eq!(up["results"][0]["preflight"]["same_language"], false);
    assert_eq!(up["results"][0]["preflight"]["skipped_chapters"], 1); // cover page skipped
    assert_eq!(up["results"][0]["preflight"]["translatable_chapters"], 1);
    let book_id = up["results"][0]["book"]["id"].as_str().unwrap().to_string();

    // 6. Duplicate upload -> SHA-256 deduplicated
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/books/upload")
                .header(COOKIE, &admin_cookie)
                .header(CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
                .body(Body::from(mp))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let dup = read_json(resp).await;
    assert_eq!(dup["results"][0]["duplicate"], true);
    assert_eq!(dup["results"][0]["book"]["id"], book_id);

    // 7. Upload Chinese EPUB (even with wrong OPF lang="en") -> whatlang detects zh & same_language=true!
    let zh_epub = build_sample_epub(
        "冬日旅人笔记",
        "林清远",
        "en", // Intentionally wrong OPF metadata to verify whatlang body detection!
        "清晨六点半的古道最安静，青石板上还浮着昨夜山岚凝成的一层薄润，每一步都能听见溪水在竹林深处转弯的声响。",
        "窗外雪落无声，案头台灯将旧地图照得一片暖黄，茶壶里的热水正轻轻冒着白气，让人只想安安静静地读完这一卷。",
    );
    let mp_zh = build_multipart_body(
        boundary,
        "files",
        "winter_notes.epub",
        "application/epub+zip",
        &zh_epub,
    );
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/books/upload")
                .header(COOKIE, &admin_cookie)
                .header(CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
                .body(Body::from(mp_zh))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let up_zh = read_json(resp).await;
    assert_eq!(up_zh["results"][0]["preflight"]["detected_language"], "zh");
    assert_eq!(up_zh["results"][0]["preflight"]["same_language"], true);
    assert_eq!(up_zh["results"][0]["preflight"]["estimated_tokens_min"], 0);
    let zh_book_id = up_zh["results"][0]["book"]["id"].as_str().unwrap().to_string();

    // 8. Admin edits metadata & tags; verify Range request on EPUB file
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/admin/books/{book_id}"))
                .header(COOKIE, &admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "tags": ["sci-fi", "精读"] }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(format!("/api/v1/books/{book_id}/file"))
                .header(COOKIE, &member_cookie)
                .header(RANGE, "bytes=0-19")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    let chunk = resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(chunk.len(), 20);

    // 9. Per-user shelf & reading state isolation
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/shelves")
                .header(COOKIE, &member_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"name": "Lin's Night Reads"}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let shelf_id = read_json(resp).await["id"].as_str().unwrap().to_string();

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri(format!("/api/v1/shelves/{shelf_id}/books/{book_id}"))
                .header(COOKIE, &member_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri(format!("/api/v1/books/{book_id}/state"))
                .header(COOKIE, &member_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "status": "reading", "total_progression": 0.42 }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // Verify Admin still sees unread & 0 personal shelves
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(format!("/api/v1/books/{book_id}"))
                .header(COOKIE, &admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let admin_view = read_json(resp).await;
    assert_eq!(admin_view["state"]["status"], "unread");
    assert_eq!(admin_view["shelf_ids"].as_array().unwrap().len(), 0);

    // Verify Member sees reading & 1 shelf
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(format!("/api/v1/books/{book_id}"))
                .header(COOKIE, &member_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let member_view = read_json(resp).await;
    assert_eq!(member_view["state"]["status"], "reading");
    assert_eq!(member_view["shelf_ids"][0], shelf_id);

    // 10. Delete Chinese book & verify blob removed
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(format!("/api/v1/books/{zh_book_id}"))
                .header(COOKIE, &admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let zh_sha = read_json(resp).await["sha256"].as_str().unwrap().to_string();
    assert!(storage.exists(BlobKind::Book, &format!("{zh_sha}.epub")).await.unwrap());

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/admin/books/{zh_book_id}"))
                .header(COOKIE, &admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(!storage.exists(BlobKind::Book, &format!("{zh_sha}.epub")).await.unwrap());
}
