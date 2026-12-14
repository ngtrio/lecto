use lecto_backend::openapi::ApiDoc;
use utoipa::OpenApi;

fn main() -> anyhow::Result<()> {
    let json = serde_json::to_string_pretty(&ApiDoc::openapi())?;
    if let Some(out_path) = std::env::args().nth(1) {
        if let Some(parent) = std::path::Path::new(&out_path).parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&out_path, format!("{json}\n"))?;
    } else {
        println!("{json}");
    }
    Ok(())
}
