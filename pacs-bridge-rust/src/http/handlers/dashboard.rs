use laravel::http::{Response, header};
use laravel::view::Html;

use crate::pacs::paths;

/// Halaman dashboard (SPA statis yang memanggil REST API, sama seperti versi PHP).
pub async fn show() -> Response {
    match std::fs::read_to_string(paths::dashboard_file()) {
        Ok(html) => Html::raw(html)
            .with_header(header::CONTENT_TYPE, "text/html; charset=utf-8")
            .with_header(header::CACHE_CONTROL, "no-store")
            .into_response(),
        Err(_) => crate::pacs::respond::json(
            serde_json::json!({
                "error": "Internal error",
                "code": "DASHBOARD_MISSING",
                "message": "File dashboard.html tidak ditemukan di server.",
            }),
            500,
        ),
    }
}

use laravel::http::IntoResponse;
