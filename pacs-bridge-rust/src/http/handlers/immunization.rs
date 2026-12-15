use laravel::axum::body::Bytes;
use laravel::axum::extract::Extension;
use laravel::http::Response;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::pacs::audit;
use crate::pacs::auth::{self, AuthContext};
use crate::pacs::eresume::normalize_ymd;
use crate::pacs::error::BridgeError;
use crate::pacs::immunization::{self, ImmunizationFilter, ImmunizationService};
use crate::pacs::respond;

fn filter_from_query(query: &std::collections::HashMap<String, String>) -> ImmunizationFilter {
    ImmunizationFilter {
        tgl_awal: normalize_ymd(&respond::query_value(query, "tgl_awal")),
        tgl_akhir: normalize_ymd(&respond::query_value(query, "tgl_akhir")),
        status_sync: respond::query_value(query, "status_sync").to_lowercase(),
        kfa_status: respond::query_value(query, "kfa_status").to_lowercase(),
        search: respond::query_value(query, "search"),
    }
}

fn admin_user(context: &AuthContext) -> String {
    context.user.clone().unwrap_or_else(|| "admin".to_owned())
}

/// `GET /immunization` — daftar pengeluaran vaksin (Immunization) sesuai filter.
pub async fn list(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let query = respond::query_map(&request);
    let filter = filter_from_query(&query);
    let service = ImmunizationService::new();
    let items = service.list(&filter);
    let summary = json!({
        "total": items.len(),
        "pending": items.iter().filter(|row| row.get("satusehat_sync_status").and_then(Value::as_str) == Some("pending")).count(),
        "synced": items.iter().filter(|row| row.get("satusehat_sync_status").and_then(Value::as_str) == Some("synced")).count(),
        "error": items.iter().filter(|row| row.get("satusehat_sync_status").and_then(Value::as_str) == Some("error")).count(),
        "mapped": items.iter().filter(|row| row.get("has_kfa").and_then(Value::as_bool) == Some(true)).count(),
        "unmapped": items.iter().filter(|row| row.get("has_kfa").and_then(Value::as_bool) == Some(false)).count(),
    });
    Ok(respond::ok(json!({ "summary": summary, "items": items })))
}

/// `POST /immunization/fetch` — tarik laporan pengeluaran vaksin SIMRS ke penyimpanan RIS.
pub async fn fetch(
    Extension(context): Extension<AuthContext>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let data = respond::body_object(&body)?;
    let mut tgl_awal = normalize_ymd(&respond::text_of(&data, "tgl_awal"));
    let mut tgl_akhir = normalize_ymd(&respond::text_of(&data, "tgl_akhir"));
    if tgl_awal.is_empty() || tgl_akhir.is_empty() {
        let (from_dmy, to_dmy) = crate::pacs::satusehat::date_window(7);
        if tgl_awal.is_empty() {
            tgl_awal = normalize_ymd(&from_dmy);
        }
        if tgl_akhir.is_empty() {
            tgl_akhir = normalize_ymd(&to_dmy);
        }
    }
    let result = ImmunizationService::new()
        .fetch_from_simrs(&tgl_awal, &tgl_akhir, &admin_user(&context))
        .await?;
    let mut event = Map::new();
    for key in [
        "from",
        "to",
        "fetched",
        "inserted",
        "updated",
        "skipped",
        "kfa_resolved",
        "kfa_unmapped",
        "batch_rows",
        "batch_matched",
    ] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "immunization.fetch", Some(&event));
    Ok(respond::ok(result))
}

/// `GET /immunization/{id}` — detail satu baris Immunization + log sinkron.
pub async fn detail(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let id = id.parse::<u64>().unwrap_or(0);
    let Some(record) = ImmunizationService::new().get(id) else {
        return Err(BridgeError::not_found(
            "NOT_FOUND",
            "Data Immunization tidak ditemukan.",
        ));
    };
    Ok(respond::ok(json!({
        "item": immunization::record_value(&record),
        "logs": record.logs,
    })))
}

/// `GET /immunization/kfa-search?q=` — cari kandidat kode KFA resmi di API SATUSEHAT.
pub async fn kfa_search(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let query = respond::query_map(&request);
    let q = respond::query_value(&query, "q");
    let items = ImmunizationService::new().search_kfa(&q).await?;
    Ok(respond::ok(json!({ "items": items })))
}

/// `POST /immunization/resolve-kfa` — resolve otomatis mapping KFA untuk semua nama vaksin yang belum terpetakan.
pub async fn resolve_kfa(
    Extension(context): Extension<AuthContext>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let result = ImmunizationService::new().resolve_all_kfa().await?;
    let mut event = Map::new();
    for key in ["resolved", "unmapped"] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "immunization.resolve_kfa", Some(&event));
    Ok(respond::ok(result))
}

/// `POST /immunization/{id}/kfa` — set mapping KFA manual (atau resolve ulang otomatis bila `kfa_code` kosong).
pub async fn set_kfa(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let id = id.parse::<u64>().unwrap_or(0);
    let data = respond::body_object(&body)?;
    let result = ImmunizationService::new()
        .set_kfa_mapping(
            id,
            &respond::text_of(&data, "kfa_code"),
            &respond::text_of(&data, "kfa_name"),
            &respond::text_of(&data, "kfa_brand"),
            &respond::text_of(&data, "kfa_type"),
            &admin_user(&context),
        )
        .await?;
    let mut event = Map::new();
    event.insert("id".to_owned(), json!(id));
    if let Some(code) = result.get("kfa").and_then(|kfa| kfa.get("kfa_code")) {
        event.insert("kfa_code".to_owned(), code.clone());
    }
    audit::event(&context.actor(None), "immunization.set_kfa", Some(&event));
    Ok(respond::ok(result))
}

/// `POST /immunization/{id}/sync` — kirim/perbarui Immunization ke SATUSEHAT.
pub async fn sync(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let id = id.parse::<u64>().unwrap_or(0);
    let result = ImmunizationService::new()
        .sync(id, &admin_user(&context))
        .await?;
    let mut event = Map::new();
    event.insert("id".to_owned(), json!(id));
    for key in ["success", "status", "message", "immunization_id"] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "immunization.sync", Some(&event));
    Ok(respond::ok(result))
}

/// `POST /immunization/sync` — sinkronisasi batch (ids opsional, default yang belum terkirim/berubah).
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
    let result = ImmunizationService::new()
        .sync_batch(&ids, limit, &admin_user(&context))
        .await?;
    let mut event = Map::new();
    for key in ["total", "synced", "failed"] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "immunization.sync_batch", Some(&event));
    Ok(respond::ok(result))
}
