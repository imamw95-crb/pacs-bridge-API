use laravel::axum::body::Bytes;
use laravel::axum::extract::Extension;
use laravel::http::Response;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::pacs::audit;
use crate::pacs::auth::{self, AuthContext};
use crate::pacs::error::BridgeError;
use crate::pacs::immunization::ImmunizationService;
use crate::pacs::kfa_master::KfaMasterService;
use crate::pacs::medication::MedicationService;
use crate::pacs::respond;
use crate::pacs::satusehat::SatusehatConfig;

/// `POST /kfa/download` — unduh seluruh master KFA obat dari SATUSEHAT ke `data/kfa-master.json`.
pub async fn kfa_download(
    Extension(context): Extension<AuthContext>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let config = SatusehatConfig::load();
    let result = KfaMasterService::new().download(&config).await?;
    let mut event = Map::new();
    for key in ["total", "items", "pages", "file_size"] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "kfa.download", Some(&event));
    Ok(respond::ok(result))
}

/// `POST /kfa/match` — cocokkan nama obat SIMRS dengan master KFA lokal.
pub async fn kfa_match(
    Extension(context): Extension<AuthContext>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let result = MedicationService::new().match_kfa_with_master(false)?;
    let mut event = Map::new();
    for key in [
        "matched_count",
        "unmatched_count",
        "mapped_records",
        "unmapped_records",
    ] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "kfa.match", Some(&event));
    Ok(respond::ok(result))
}

fn admin_user(context: &AuthContext) -> String {
    context.user.clone().unwrap_or_else(|| "admin".to_owned())
}

/// `GET /e-resume/{id}/medications` — daftar obat E-Resume yang sudah di-fetch & mapping KFA.
pub async fn list(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let resume_id = id.parse::<u64>().unwrap_or(0);
    let items = MedicationService::new().list_for_resume(resume_id);
    Ok(respond::ok(json!({ "items": items })))
}

/// `POST /e-resume/{id}/medications/fetch` — tarik obat E-Resume dari SIMRS lalu resolve KFA.
pub async fn fetch(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let resume_id = id.parse::<u64>().unwrap_or(0);
    let result = MedicationService::new()
        .fetch_for_resume(resume_id, &admin_user(&context))
        .await?;
    let mut event = Map::new();
    event.insert("resume_record_id".to_owned(), json!(resume_id));
    for key in ["resume_id", "fetched", "inserted", "updated", "kfa_resolved", "kfa_unmapped"] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "medication.fetch", Some(&event));
    Ok(respond::ok(result))
}

/// `POST /e-resume/{id}/medication-statements/fetch` — tarik riwayat obat RM Digital SIMRS.
pub async fn fetch_statements(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let resume_id = id.parse::<u64>().unwrap_or(0);
    let result = MedicationService::new()
        .fetch_rm_digital_for_resume(resume_id, &admin_user(&context))
        .await?;
    let mut event = Map::new();
    event.insert("resume_record_id".to_owned(), json!(resume_id));
    for key in ["resume_id", "fetched", "inserted", "updated", "kfa_resolved", "kfa_unmapped"] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "medication_statement.fetch", Some(&event));
    Ok(respond::ok(result))
}

/// `POST /e-resume/{id}/medication-statements/sync` — kirim MedicationStatement SATUSEHAT.
pub async fn sync_statements(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let resume_id = id.parse::<u64>().unwrap_or(0);
    let data = respond::body_object(&body).unwrap_or_default();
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
    let limit = data
        .get("limit")
        .and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        })
        .map(|value| value as usize)
        .unwrap_or(1);
    let result = MedicationService::new()
        .sync_statements_for_resume(resume_id, &ids, limit, &admin_user(&context))
        .await?;
    let mut event = Map::new();
    event.insert("resume_record_id".to_owned(), json!(resume_id));
    for key in ["total", "synced", "failed"] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "medication_statement.sync", Some(&event));
    Ok(respond::ok(result))
}

/// `GET /medications/kfa-search?q=` — cari kandidat kode KFA obat di SATUSEHAT.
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

/// `POST /medications/{id}/kfa` — set mapping KFA manual untuk satu obat.
pub async fn set_kfa(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let id = id.parse::<u64>().unwrap_or(0);
    let data = respond::body_object(&body)?;
    let result = MedicationService::new()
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
    audit::event(&context.actor(None), "medication.set_kfa", Some(&event));
    Ok(respond::ok(result))
}

/// `POST /e-resume/{id}/medications/sync` — kirim sample Medication/MedicationRequest/MedicationDispense.
pub async fn sync(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let resume_id = id.parse::<u64>().unwrap_or(0);
    let data = respond::body_object(&body).unwrap_or_default();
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
    let limit = data
        .get("limit")
        .and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        })
        .map(|value| value as usize)
        .unwrap_or(1);
    let result = MedicationService::new()
        .sync_for_resume(resume_id, &ids, limit, &admin_user(&context))
        .await?;
    let mut event = Map::new();
    event.insert("resume_record_id".to_owned(), json!(resume_id));
    for key in ["total", "synced", "failed"] {
        if let Some(value) = result.get(key) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "medication.sync", Some(&event));
    Ok(respond::ok(result))
}
