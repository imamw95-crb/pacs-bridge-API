use laravel::http::Response;
use serde_json::json;

use crate::pacs::respond;

/// Endpoint tidak dikenal (`ENDPOINT_NOT_FOUND`).
pub async fn not_found(request: laravel::http::Request) -> Response {
    respond::json(
        json!({
            "error": "Data tidak ditemukan",
            "code": "ENDPOINT_NOT_FOUND",
            "message": format!(
                "Endpoint {} tidak dikenal. Lihat API.md untuk daftar endpoint.",
                request.path()
            ),
        }),
        404,
    )
}
