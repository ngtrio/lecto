#![allow(dead_code)]

use std::io::{Cursor, Write};
use std::path::Path;

use axum::body::Body;
use axum::http::header::{CONTENT_TYPE, COOKIE, SET_COOKIE};
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use lecto_backend::build_router;
use lecto_backend::config::AppConfig;
use lecto_backend::db::init_db;
use lecto_backend::state::AppState;
use serde_json::Value;
use tower::ServiceExt;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

pub struct AppClient {
    pub app: Router,
    pub state: AppState,
    _tmp: tempfile::TempDir,
}

impl AppClient {
    pub async fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let config = AppConfig::for_test(tmp.path().to_path_buf());
        Self::with_config(tmp, config).await
    }

    pub async fn with_config(tmp: tempfile::TempDir, config: AppConfig) -> Self {
        let db = init_db(&config.database_url).await.unwrap();
        let state = AppState::init(db, config).await.unwrap();
        let app = build_router(state.clone());
        Self { app, state, _tmp: tmp }
    }

    pub fn data_dir(&self) -> &Path {
        self._tmp.path()
    }

    pub async fn req(&self, method: Method, uri: &str, cookie: &str, body: Option<Value>) -> axum::response::Response {
        let mut b = Request::builder().method(method).uri(uri);
        if !cookie.is_empty() {
            b = b.header(COOKIE, cookie);
        }
        let body = if let Some(v) = body {
            b = b.header(CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        } else {
            Body::empty()
        };
        self.app.clone().oneshot(b.body(body).unwrap()).await.unwrap()
    }

    pub async fn multipart(
        &self,
        method: Method,
        uri: &str,
        cookie: &str,
        part: (&str, &str, &str),
        data: &[u8],
    ) -> axum::response::Response {
        let (field_name, filename, content_type) = part;
        let boundary = "----LectoTestBoundary";
        let mut mp = Vec::new();
        write!(
            mp,
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field_name}\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
        )
        .unwrap();
        mp.extend_from_slice(data);
        write!(mp, "\r\n--{boundary}--\r\n").unwrap();

        self.app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(COOKIE, cookie)
                    .header(CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
                    .body(Body::from(mp))
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    pub async fn upload_epub(&self, admin_cookie: &str, filename: &str, bytes: &[u8]) -> Value {
        let resp = self
            .multipart(Method::POST, "/api/v1/admin/books/upload", admin_cookie, ("files", filename, "application/epub+zip"), bytes)
            .await;
        assert_eq!(resp.status(), StatusCode::OK);
        read_json(resp).await
    }
}

pub fn build_multi_chapter_epub(
    title: &str,
    author: &str,
    opf_lang: &str,
    chapters: &[(&str, &str, &[&str])],
) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zip.start_file("mimetype", opts).unwrap();
        zip.write_all(b"application/epub+zip").unwrap();
        zip.start_file("META-INF/container.xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
        )
        .unwrap();

        let mut manifest = String::from(
            r#"<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/><item id="cover-img" href="images/cover.png" media-type="image/png" properties="cover-image"/><item id="cover-page" href="cover.xhtml" media-type="application/xhtml+xml"/>"#,
        );
        let mut spine = String::from(r#"<itemref idref="cover-page"/>"#);
        let mut nav_items = String::from(r#"<li><a href="cover.xhtml">Cover</a></li>"#);
        for (i, (href, ch_title, _)) in chapters.iter().enumerate() {
            let id = format!("ch{}", i + 1);
            manifest.push_str(&format!("\n<item id=\"{id}\" href=\"{href}\" media-type=\"application/xhtml+xml\"/>"));
            spine.push_str(&format!("\n<itemref idref=\"{id}\"/>"));
            nav_items.push_str(&format!("\n<li><a href=\"{href}\">{ch_title}</a></li>"));
        }
        let opf = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>{title}</dc:title><dc:creator>{author}</dc:creator><dc:language>{opf_lang}</dc:language><dc:description>Integration test book.</dc:description></metadata><manifest>{manifest}</manifest><spine>{spine}</spine></package>"#
        );
        zip.start_file("OEBPS/content.opf", opts).unwrap();
        zip.write_all(opf.as_bytes()).unwrap();
        zip.start_file("OEBPS/images/cover.png", opts).unwrap();
        zip.write_all(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R']).unwrap();
        zip.start_file("OEBPS/nav.xhtml", opts).unwrap();
        zip.write_all(
            format!(
                r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol>{nav_items}</ol></nav></body></html>"#
            )
            .as_bytes(),
        )
        .unwrap();
        zip.start_file("OEBPS/cover.xhtml", opts).unwrap();
        zip.write_all(
            br#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body epub:type="cover"><img src="images/cover.png" alt="cover"/></body></html>"#,
        )
        .unwrap();

        for (href, ch_title, paras) in chapters {
            let mut body = format!("<h1>{ch_title}</h1>\n");
            for p in *paras {
                body.push_str(&format!("<p>{p}</p>\n"));
            }
            zip.start_file(format!("OEBPS/{href}"), opts).unwrap();
            zip.write_all(
                format!(r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><body>{body}</body></html>"#)
                    .as_bytes(),
            )
            .unwrap();
        }
        zip.finish().unwrap();
    }
    cursor.into_inner()
}

pub async fn read_json(resp: axum::response::Response) -> Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|e| panic!("invalid json ({e}): {}", String::from_utf8_lossy(&bytes)))
}

pub async fn read_text(resp: axum::response::Response) -> String {
    String::from_utf8(resp.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap()
}

pub fn extract_session_cookie(resp: &axum::response::Response) -> String {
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
