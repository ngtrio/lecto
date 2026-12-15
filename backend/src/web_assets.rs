use axum::body::Body;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use rust_embed::Embed;

#[derive(Embed)]
#[folder = "$CARGO_MANIFEST_DIR/../web/dist"]
struct WebAssets;

fn asset_response(data: Vec<u8>, mime: &str, cache: &str) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, mime)
        .header(CACHE_CONTROL, cache)
        .body(Body::from(data))
        .unwrap()
}

pub async fn serve_spa(uri: Uri) -> Response {
    let raw_path = uri.path().trim_start_matches('/');
    if raw_path.starts_with("api/") {
        return Response::builder().status(StatusCode::NOT_FOUND).body(Body::from("Not Found")).unwrap();
    }

    let candidate = if raw_path.is_empty() { "index.html" } else { raw_path };
    if let Some(file) = WebAssets::get(candidate) {
        let mime = mime_guess::from_path(candidate).first_or_octet_stream().to_string();
        let cache = if candidate.starts_with("assets/") {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        return asset_response(file.data.into_owned(), &mime, cache);
    }

    if let Some(index) = WebAssets::get("index.html") {
        return asset_response(index.data.into_owned(), "text/html; charset=utf-8", "no-cache");
    }

    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .body(Body::from("Frontend bundle not found"))
        .unwrap()
}
