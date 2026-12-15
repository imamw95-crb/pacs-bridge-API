use laravel::axum::body::Bytes;
use laravel::axum::extract::Extension;
use laravel::http::{IntoResponse, Response, header};
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::pacs::audit;
use crate::pacs::auth::{self, AuthContext};
use crate::pacs::error::BridgeError;
use crate::pacs::prognas::{self, PrognasFilter, PrognasService};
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

fn filter_from_query(query: &std::collections::HashMap<String, String>) -> PrognasFilter {
    PrognasFilter {
        tgl_awal: normalize_date(&respond::query_value(query, "tgl_awal")),
        tgl_akhir: normalize_date(&respond::query_value(query, "tgl_akhir")),
        jenis_layanan: respond::query_value(query, "jenis_layanan").to_uppercase(),
        status_sync: respond::query_value(query, "status_sync").to_lowercase(),
        search: respond::query_value(query, "search"),
    }
}

fn admin_user(context: &AuthContext) -> String {
    context.user.clone().unwrap_or_else(|| "admin".to_owned())
}

/// `GET /prognas-tb/registrations` — daftar register TB sesuai filter.
pub async fn list(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let query = respond::query_map(&request);
    let filter = filter_from_query(&query);
    let service = PrognasService::new();
    let items = service.list(&filter);
    let summary = json!({
        "total": items.len(),
        "pending": items.iter().filter(|row| row.get("satusehat_sync_status").and_then(Value::as_str) == Some("pending")).count(),
        "synced": items.iter().filter(|row| row.get("satusehat_sync_status").and_then(Value::as_str) == Some("synced")).count(),
        "error": items.iter().filter(|row| row.get("satusehat_sync_status").and_then(Value::as_str) == Some("error")).count(),
    });
    Ok(respond::ok(json!({ "summary": summary, "items": items })))
}

/// `GET /prognas-tb/registrations/{id}` — detail + log sync.
pub async fn detail(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let id = id.parse::<u64>().unwrap_or(0);
    let service = PrognasService::new();
    let Some(record) = service.get(id) else {
        return Err(BridgeError::not_found("NOT_FOUND", "Data register TB tidak ditemukan."));
    };
    Ok(respond::ok(json!({
        "item": serde_json::to_value(&record).unwrap_or_else(|_| json!({})),
        "logs": record.logs,
    })))
}

/// `POST /prognas-tb/registrations`
pub async fn create(
    Extension(context): Extension<AuthContext>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let data = respond::body_object(&body)?;
    let rec = PrognasService::new().add(&data, &admin_user(&context))?;
    audit_prognas(&context, "prognas_tb.create", &rec);
    Ok(respond::json(
        json!({"success": true, "message": "Data register TB berhasil disimpan.", "id": rec.id}),
        201,
    ))
}

/// `PUT /prognas-tb/registrations/{id}`
pub async fn update(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let id = id.parse::<u64>().unwrap_or(0);
    let data = respond::body_object(&body)?;
    let rec = PrognasService::new().update(id, &data, &admin_user(&context))?;
    audit_prognas(&context, "prognas_tb.update", &rec);
    Ok(respond::ok(json!({"success": true, "message": "Data register TB diperbarui."})))
}

/// `POST /prognas-tb/registrations/{id}/ktp`
pub async fn update_ktp(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let id = id.parse::<u64>().unwrap_or(0);
    let data = respond::body_object(&body)?;
    let nik = respond::text_of(&data, "nik");
    let rec = PrognasService::new().update_ktp(id, &nik, &admin_user(&context))?;
    audit_prognas(&context, "prognas_tb.update_ktp", &rec);
    Ok(respond::ok(json!({"success": true, "message": "No. KTP/NIK diperbarui."})))
}

/// `POST /prognas-tb/registrations/{id}/antihiv`
pub async fn update_antihiv(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let id = id.parse::<u64>().unwrap_or(0);
    let data = respond::body_object(&body)?;
    let status = respond::text_of(&data, "status_anti_hiv");
    let rec = PrognasService::new().update_antihiv(id, &status, &admin_user(&context))?;
    audit_prognas(&context, "prognas_tb.update_antihiv", &rec);
    Ok(respond::ok(json!({"success": true, "message": "Status ANTI HIV diperbarui."})))
}

/// `POST /prognas-tb/registrations/{id}/sync`
pub async fn sync(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let id = id.parse::<u64>().unwrap_or(0);
    let result = PrognasService::new().sync(id, &admin_user(&context)).await?;
    let mut event = Map::new();
    event.insert("id".to_owned(), json!(id));
    for key in ["success", "status", "message", "episode_of_care_id"] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "prognas_tb.sync", Some(&event));
    Ok(respond::ok(result))
}

/// `GET /prognas-tb/monitoring?tanggal=YYYY-MM-DD&jenis=RAJAL&q=`
pub async fn monitoring(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let query = respond::query_map(&request);
    let tanggal = respond::query_value(&query, "tanggal");
    let jenis = respond::query_value(&query, "jenis");
    let q = respond::query_value(&query, "q");
    let rows = prognas::monitoring_candidates(&tanggal, &jenis, &q).await?;
    Ok(respond::ok(json!({"success": true, "rows": rows})))
}

/// `GET /prognas-tb/export` — unduh Excel sesuai filter.
pub async fn export(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let query = respond::query_map(&request);
    let filter = filter_from_query(&query);
    let service = PrognasService::new();
    let html = prognas::export_excel_html(&service, &filter);
    let filename = format!("Register_Pasien_TB_SITB_{}.xls", audit::local_parts().0);
    let headers = [
        (header::CONTENT_TYPE, "application/vnd.ms-excel; charset=utf-8".to_owned()),
        (
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        ),
    ];
    Ok((headers, format!("\u{feff}{html}")).into_response())
}

fn audit_prognas(context: &AuthContext, event: &str, rec: &crate::pacs::prognas::PrognasTbRecord) {
    let mut data = Map::new();
    data.insert("id".to_owned(), json!(rec.id));
    data.insert("no_sitb".to_owned(), json!(rec.no_sitb));
    audit::event(&context.actor(None), event, Some(&data));
}
