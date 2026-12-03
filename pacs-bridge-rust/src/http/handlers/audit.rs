use laravel::axum::extract::Extension;
use laravel::http::Response;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::pacs::audit;
use crate::pacs::auth::{self, AuthContext};
use crate::pacs::error::BridgeError;
use crate::pacs::respond;

/// `GET /audit` — riwayat audit (hanya sesi login manager).
pub async fn index(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require_staff(&context)?;
    if !context.session_valid || !context.is_admin {
        return Err(BridgeError::forbidden(
            "Riwayat audit hanya bisa dibaca dengan sesi login manager.",
        ));
    }

    let query = respond::query_map(&request);
    let limit = respond::query_value(&query, "limit")
        .parse::<usize>()
        .unwrap_or(50)
        .clamp(1, 500);

    let mut filters: Vec<(String, String)> = Vec::new();
    for key in ["event", "accession", "method", "status", "user", "auth"] {
        let value = respond::query_value(&query, key);
        if !value.is_empty() {
            filters.push((key.to_owned(), value));
        }
    }

    let mut rows = audit::tail(limit, &filters);
    rows.reverse();

    let filter_map: Map<String, Value> = filters
        .into_iter()
        .map(|(key, value)| (key, Value::String(value)))
        .collect();

    Ok(respond::ok(json!({
        "count": rows.len(),
        "filters": Value::Object(filter_map),
        "entries": rows,
    })))
}
