use laravel::axum::body::Bytes;
use laravel::axum::extract::Extension;
use laravel::http::Response;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::pacs::audit;
use crate::pacs::auth::{self, AuthContext};
use crate::pacs::eresume::{self, ResumeFilter, ResumeService};
use crate::pacs::error::BridgeError;
use crate::pacs::respond;

fn filter_from_query(query: &std::collections::HashMap<String, String>) -> ResumeFilter {
    ResumeFilter {
        tgl_awal: eresume::normalize_ymd(&respond::query_value(query, "tgl_awal")),
        tgl_akhir: eresume::normalize_ymd(&respond::query_value(query, "tgl_akhir")),
        status_sync: respond::query_value(query, "status_sync").to_lowercase(),
        ttd: respond::query_value(query, "ttd"),
        search: respond::query_value(query, "search"),
    }
}

fn admin_user(context: &AuthContext) -> String {
    context.user.clone().unwrap_or_else(|| "admin".to_owned())
}

/// `GET /e-resume` — daftar E-Resume (Resume Medis Rawat Inap) sesuai filter.
pub async fn list(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let query = respond::query_map(&request);
    let filter = filter_from_query(&query);
    let service = ResumeService::new();
    let items = service.list(&filter);
    let summary = json!({
        "total": items.len(),
        "pending": items.iter().filter(|row| row.get("satusehat_sync_status").and_then(Value::as_str) == Some("pending")).count(),
        "synced": items.iter().filter(|row| row.get("satusehat_sync_status").and_then(Value::as_str) == Some("synced")).count(),
        "error": items.iter().filter(|row| row.get("satusehat_sync_status").and_then(Value::as_str) == Some("error")).count(),
    });
    Ok(respond::ok(json!({ "summary": summary, "items": items })))
}

/// `POST /e-resume/fetch` — tarik daftar E-Resume dari SIMRS (opsional sekalian detail).
pub async fn fetch(
    Extension(context): Extension<AuthContext>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let data = respond::body_object(&body)?;
    let mut tgl_awal = eresume::normalize_ymd(&respond::text_of(&data, "tgl_awal"));
    let mut tgl_akhir = eresume::normalize_ymd(&respond::text_of(&data, "tgl_akhir"));
    if tgl_awal.is_empty() || tgl_akhir.is_empty() {
        let (from_dmy, to_dmy) = crate::pacs::satusehat::date_window(7);
        if tgl_awal.is_empty() {
            tgl_awal = eresume::normalize_ymd(&from_dmy);
        }
        if tgl_akhir.is_empty() {
            tgl_akhir = eresume::normalize_ymd(&to_dmy);
        }
    }
    let with_detail = data
        .get("with_detail")
        .map(crate::pacs::config::is_truthy)
        .unwrap_or(false);
    let result = ResumeService::new()
        .fetch_from_simrs(&tgl_awal, &tgl_akhir, with_detail, &admin_user(&context))
        .await?;
    let mut event = Map::new();
    for key in ["from", "to", "fetched", "inserted", "updated", "skipped"] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "e_resume.fetch", Some(&event));
    Ok(respond::ok(result))
}

/// `GET /e-resume/{id}` — detail E-Resume + log sinkron SATUSEHAT.
pub async fn detail(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let id = id.parse::<u64>().unwrap_or(0);
    let service = ResumeService::new();
    let Some(record) = service.get(id) else {
        return Err(BridgeError::not_found(
            "NOT_FOUND",
            "Data E-Resume tidak ditemukan.",
        ));
    };
    Ok(respond::ok(json!({
        "item": eresume::record_value(&record),
        "logs": record.logs,
    })))
}

/// `POST /e-resume/{id}/detail` — ambil/segarkan detail E-Resume dari SIMRS.
pub async fn fetch_detail(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let id = id.parse::<u64>().unwrap_or(0);
    let record = ResumeService::new()
        .fetch_detail(id, &admin_user(&context))
        .await?;
    let mut event = Map::new();
    event.insert("id".to_owned(), json!(id));
    event.insert("resume_id".to_owned(), json!(record.resume_id));
    audit::event(&context.actor(None), "e_resume.fetch_detail", Some(&event));
    Ok(respond::ok(json!({
        "success": true,
        "item": eresume::record_value(&record),
        "logs": record.logs,
    })))
}

/// `POST /e-resume/{id}/create-encounter` — buat Encounter SATUSEHAT dari data pasien/registrasi SIMRS.
pub async fn create_encounter(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let id = id.parse::<u64>().unwrap_or(0);
    let dry_run = if body.is_empty() {
        false
    } else {
        let data = respond::body_object(&body)?;
        data.get("dry_run")
            .map(crate::pacs::config::is_truthy)
            .unwrap_or(false)
    };
    let result = ResumeService::new()
        .create_encounter(id, &admin_user(&context), dry_run)
        .await?;
    let mut event = Map::new();
    event.insert("id".to_owned(), json!(id));
    event.insert("dry_run".to_owned(), json!(dry_run));
    for key in ["action", "encounter_id", "message"] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "e_resume.create_encounter", Some(&event));
    Ok(respond::ok(result))
}

/// `POST /e-resume/create-encounters` — buat Encounter untuk E-Resume yang belum punya Encounter.
pub async fn create_encounters(
    Extension(context): Extension<AuthContext>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let data = respond::body_object(&body)?;
    let ids = data
        .get("ids")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.as_u64()
                        .or_else(|| item.as_str().and_then(|text| text.trim().parse().ok()))
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let limit = respond::text_of(&data, "limit")
        .parse::<usize>()
        .unwrap_or(10);
    let dry_run = data
        .get("dry_run")
        .map(crate::pacs::config::is_truthy)
        .unwrap_or(false);
    let result = ResumeService::new()
        .create_missing_encounters(&ids, limit, dry_run, &admin_user(&context))
        .await?;
    let mut event = Map::new();
    event.insert("dry_run".to_owned(), json!(dry_run));
    for key in ["total", "created", "reused", "failed"] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(
        &context.actor(None),
        "e_resume.create_encounters",
        Some(&event),
    );
    Ok(respond::ok(result))
}

/// `POST /e-resume/{id}/sync` — kirim/perbarui Composition ke SATUSEHAT.
pub async fn sync(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let id = id.parse::<u64>().unwrap_or(0);
    let result = ResumeService::new()
        .sync(id, &admin_user(&context))
        .await?;
    let mut event = Map::new();
    event.insert("id".to_owned(), json!(id));
    for key in ["success", "status", "message", "composition_id"] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "e_resume.sync", Some(&event));
    Ok(respond::ok(result))
}

/// `POST /e-resume/sync` — sinkronisasi batch (ids opsional, default yang belum terkirim/berubah).
pub async fn sync_batch(
    Extension(context): Extension<AuthContext>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let data = respond::body_object(&body)?;
    let ids = data
        .get("ids")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.as_u64()
                        .or_else(|| item.as_str().and_then(|text| text.trim().parse().ok()))
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let limit = respond::text_of(&data, "limit")
        .parse::<usize>()
        .unwrap_or(0);
    let result = ResumeService::new()
        .sync_batch(&ids, limit, &admin_user(&context))
        .await?;
    let mut event = Map::new();
    for key in ["total", "synced", "failed"] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "e_resume.sync_batch", Some(&event));
    Ok(respond::ok(result))
}
