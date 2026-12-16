use laravel::axum::body::Bytes;
use laravel::axum::extract::Extension;
use laravel::http::Response;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::pacs::audit;
use crate::pacs::auth::{self, AuthContext};
use crate::pacs::error::BridgeError;
use crate::pacs::hiv::{HivFilter, HivService};
use crate::pacs::respond;

fn normalize_date(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 10 && value.as_bytes().get(4) == Some(&b'-') {
        return value[0..10].to_owned();
    }
    let mut parts = value.split('/');
    if let (Some(d), Some(m), Some(y)) = (parts.next(), parts.next(), parts.next())
        && let (Ok(d), Ok(m), Ok(y)) = (
            d.trim().parse::<u32>(),
            m.trim().parse::<u32>(),
            y.trim().parse::<i32>(),
        )
    {
        return format!("{y:04}-{m:02}-{d:02}");
    }
    String::new()
}

fn admin_user(context: &AuthContext) -> String {
    context.user.clone().unwrap_or_else(|| "admin".to_owned())
}

/// `GET /hiv/registrations`
pub async fn list(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let query = respond::query_map(&request);
    let filter = HivFilter {
        tgl_awal: normalize_date(&respond::query_value(&query, "tgl_awal")),
        tgl_akhir: normalize_date(&respond::query_value(&query, "tgl_akhir")),
        status_sync: respond::query_value(&query, "status_sync").to_lowercase(),
        search: respond::query_value(&query, "search"),
    };
    let items = HivService::new().list(&filter);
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
        },
        "items": items,
    })))
}

/// `GET /hiv/registrations/{id}`
pub async fn detail(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let id = id.parse::<u64>().unwrap_or(0);
    let Some(record) = HivService::new().get(id) else {
        return Err(BridgeError::not_found("NOT_FOUND", "Data HIV tidak ditemukan."));
    };
    Ok(respond::ok(json!({
        "item": serde_json::to_value(&record).unwrap_or_else(|_| json!({})),
        "logs": record.logs,
    })))
}

/// `POST /hiv/fetch`
pub async fn fetch(
    Extension(context): Extension<AuthContext>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let data = respond::body_object(&body)?;
    let mut tgl_awal = normalize_date(&respond::text_of(&data, "tgl_awal"));
    let mut tgl_akhir = normalize_date(&respond::text_of(&data, "tgl_akhir"));
    if tgl_awal.is_empty() || tgl_akhir.is_empty() {
        let days = data
            .get("days")
            .and_then(Value::as_u64)
            .unwrap_or(7)
            .max(1) as u32;
        let (from_dmy, to_dmy) = crate::pacs::satusehat::date_window(days);
        tgl_awal = crate::pacs::eresume::normalize_ymd(&from_dmy);
        tgl_akhir = crate::pacs::eresume::normalize_ymd(&to_dmy);
    }
    let result = HivService::new()
        .fetch_from_simrs(&tgl_awal, &tgl_akhir, &admin_user(&context))
        .await?;
    let mut event = Map::new();
    event.insert("tgl_awal".to_owned(), json!(tgl_awal));
    event.insert("tgl_akhir".to_owned(), json!(tgl_akhir));
    for key in ["fetched", "inserted", "updated", "total"] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "hiv.fetch", Some(&event));
    Ok(respond::ok(result))
}

/// `POST /hiv/sync` (batch)
pub async fn sync_batch(
    Extension(context): Extension<AuthContext>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let data = respond::body_object(&body)?;
    let ids: Vec<u64> = data
        .get("ids")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.as_u64()
                        .or_else(|| item.as_str().and_then(|text| text.trim().parse().ok()))
                })
                .collect()
        })
        .unwrap_or_default();
    let limit = data
        .get("limit")
        .and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        })
        .unwrap_or(25) as usize;
    let result = HivService::new()
        .sync_batch(&ids, limit, &admin_user(&context))
        .await?;
    let mut event = Map::new();
    event.insert("total".to_owned(), result.get("total").cloned().unwrap_or(json!(0)));
    event.insert("synced".to_owned(), result.get("synced").cloned().unwrap_or(json!(0)));
    event.insert("failed".to_owned(), result.get("failed").cloned().unwrap_or(json!(0)));
    audit::event(&context.actor(None), "hiv.sync_batch", Some(&event));
    Ok(respond::ok(result))
}

/// `POST /hiv/registrations/{id}/sync`
pub async fn sync(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let id = id.parse::<u64>().unwrap_or(0);
    let result = HivService::new().sync(id, &admin_user(&context)).await?;
    let mut event = Map::new();
    event.insert("id".to_owned(), json!(id));
    for key in ["success", "status", "message", "encounter_id"] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "hiv.sync", Some(&event));
    Ok(respond::ok(result))
}
