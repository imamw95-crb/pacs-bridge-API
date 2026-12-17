use laravel::axum::body::Bytes;
use laravel::axum::extract::Extension;
use laravel::http::Response;
use serde_json::{Map, Value, json};

use crate::pacs::audit;
use crate::pacs::auth::{self, AuthContext};
use crate::pacs::error::BridgeError;
use crate::pacs::radiologi::RadiologiService;
use crate::pacs::respond;

fn admin_user(context: &AuthContext) -> String {
    context.user.clone().unwrap_or_else(|| "admin".to_owned())
}

/// `GET /radiologi/service-requests`
pub async fn list(
    Extension(context): Extension<AuthContext>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let items = RadiologiService::new().list();
    let count = |status: &str| {
        items
            .iter()
            .filter(|row| row.get("satusehat_sync_status").and_then(Value::as_str) == Some(status))
            .count()
    };
    Ok(respond::ok(json!({
        "summary": {
            "total": items.len(),
            "pending": count("pending"),
            "synced": count("synced"),
            "error": count("error"),
            "waiting_exam": count("waiting_exam"),
            "waiting_code": count("waiting_code"),
        },
        "items": items,
    })))
}

/// `POST /radiologi/sync`
pub async fn sync(
    Extension(context): Extension<AuthContext>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let data = respond::body_object(&body).unwrap_or_default();
    let days = data
        .get("days")
        .and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        })
        .unwrap_or(7)
        .clamp(1, 30) as u32;
    let limit = data
        .get("limit")
        .and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        })
        .unwrap_or(25) as usize;
    let dry_run = data
        .get("dry_run")
        .map(crate::pacs::config::is_truthy)
        .unwrap_or(false);
    let result = RadiologiService::new()
        .auto_sync(days, limit, dry_run, &admin_user(&context))
        .await?;
    let mut event = Map::new();
    event.insert("days".to_owned(), json!(days));
    event.insert("dry_run".to_owned(), json!(dry_run));
    for key in ["total", "synced", "failed"] {
        event.insert(key.to_owned(), result.get(key).cloned().unwrap_or(json!(0)));
    }
    audit::event(&context.actor(None), "radiologi.sync", Some(&event));
    Ok(respond::ok(result))
}
