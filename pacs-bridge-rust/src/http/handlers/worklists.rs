use laravel::axum::body::Bytes;
use laravel::axum::extract::Extension;
use laravel::http::Response;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::pacs::Bridge;
use crate::pacs::audit;
use crate::pacs::auth::{self, AuthContext};
use crate::pacs::error::BridgeError;
use crate::pacs::respond;

pub async fn index(Extension(context): Extension<AuthContext>) -> Result<Response, BridgeError> {
    auth::require_staff(&context)?;
    let items = Bridge::from_setting_file().worklist().all().await?;

    Ok(respond::ok(Value::Array(items)))
}

pub async fn store(
    Extension(context): Extension<AuthContext>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_staff(&context)?;
    let data = respond::body_object(&body)?;
    let result = Bridge::from_setting_file().worklist().create(&data).await?;

    let mut event = serde_json::Map::new();
    event.insert(
        "accession".to_owned(),
        result
            .get("accession_number")
            .cloned()
            .unwrap_or(Value::Null),
    );
    event.insert(
        "worklist_id".to_owned(),
        result.get("id").cloned().unwrap_or(Value::Null),
    );
    event.insert(
        "patient_id".to_owned(),
        json!(respond::text_of(&data, "patient_id")),
    );
    event.insert(
        "modality".to_owned(),
        json!(respond::text_of(&data, "modality")),
    );
    event.insert(
        "duplicate".to_owned(),
        json!(
            !result
                .get("created")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        ),
    );
    audit::event(&context.actor(None), "worklist.create", Some(&event));

    let created = result
        .get("created")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    Ok(respond::json(result, if created { 201 } else { 200 }))
}

/// Status order: `sent` / `taken` / `completed` / `cancelled`.
pub async fn status(
    Extension(context): Extension<AuthContext>,
    Params(key): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_staff(&context)?;
    let bridge = Bridge::from_setting_file();
    let entry = bridge.worklist().find_by_accession(&key).await?;

    let mut studies_service = bridge.studies();
    let studies = studies_service
        .attach_modalities(studies_service.find_by_accession(&key).await?, None)
        .await?;

    let mut created_at: Option<Value> = None;
    let mut deleted_at: Option<Value> = None;
    let mut last_event: Option<Value> = None;
    for row in audit::history(&key, 100) {
        let name = row.get("event").and_then(Value::as_str).unwrap_or("");
        let ts = row.get("ts").cloned().unwrap_or(Value::Null);
        if name == "worklist.create" && created_at.is_none() {
            created_at = Some(ts.clone());
        }
        if name == "worklist.delete" {
            deleted_at = Some(ts.clone());
        }
        if !name.is_empty() {
            last_event = Some(json!({ "event": name, "ts": ts }));
        }
    }

    let mut images = 0usize;
    let mut modalities: Vec<String> = Vec::new();
    let mut study_ids: Vec<String> = Vec::new();
    for study in &studies {
        let modality = study
            .get("MainDicomTags")
            .and_then(|tags| tags.get("Modality"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_uppercase();
        if !modality.is_empty() {
            modalities.push(modality);
        }
        let study_id = study
            .get("ID")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if !study_id.is_empty() {
            study_ids.push(study_id.clone());
            if let Ok(instances) = studies_service.instances(&study_id).await {
                images += instances.len();
            }
        }
    }

    let (status, label) = if !studies.is_empty() {
        ("completed", "Gambar sudah masuk")
    } else if entry.is_some() {
        ("sent", "Order terkirim ke alat")
    } else if deleted_at.is_some() {
        ("cancelled", "Order dibatalkan")
    } else if created_at.is_some() {
        ("taken", "Ditarik / diproses alat")
    } else {
        return Err(BridgeError::not_found(
            "ORDER_NOT_FOUND",
            format!("Order dengan AccessionNumber {key} tidak ditemukan."),
        ));
    };

    modalities.sort();
    modalities.dedup();

    Ok(respond::ok(json!({
        "accession_number": key,
        "status": status,
        "label": label,
        "worklist": {
            "present": entry.is_some(),
            "id": entry
                .as_ref()
                .and_then(|item| item.get("ID"))
                .and_then(Value::as_str)
                .unwrap_or(""),
        },
        "studies": {
            "count": studies.len(),
            "modalities": modalities,
            "images": images,
            "ids": study_ids,
        },
        "timeline": {
            "created_at": created_at,
            "deleted_at": deleted_at,
            "last_event": last_event,
        },
        "checked_at": audit::now_rfc3339(),
    })))
}

pub async fn show(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_staff(&context)?;
    let item = Bridge::from_setting_file().worklist().get(&id).await?;

    Ok(respond::ok(item))
}

pub async fn update(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_staff(&context)?;
    let data = respond::body_object(&body)?;
    let result = Bridge::from_setting_file()
        .worklist()
        .update(&id, &data)
        .await?;

    let mut event = serde_json::Map::new();
    let accession = respond::text_of(&data, "accession_number");
    event.insert(
        "accession".to_owned(),
        json!(if accession.is_empty() {
            respond::text_of_value(result.get("accession_number"))
        } else {
            accession
        }),
    );
    event.insert("worklist_id".to_owned(), json!(id));
    audit::event(&context.actor(None), "worklist.update", Some(&event));

    Ok(respond::ok(result))
}

pub async fn destroy(
    Extension(context): Extension<AuthContext>,
    Params(id): Params<String>,
) -> Result<Response, BridgeError> {
    auth::require_staff(&context)?;
    let bridge = Bridge::from_setting_file();
    let accession = bridge
        .worklist()
        .get(&id)
        .await
        .ok()
        .and_then(|entry| {
            entry
                .get("Tags")
                .and_then(|tags| tags.get("AccessionNumber"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();

    bridge.worklist().delete(&id).await?;

    let mut event = serde_json::Map::new();
    event.insert("accession".to_owned(), json!(accession));
    event.insert("worklist_id".to_owned(), json!(id));
    audit::event(&context.actor(None), "worklist.delete", Some(&event));

    Ok(respond::ok(json!({ "deleted": id })))
}

/// `GET /accession` — nomor accession baru dengan format alat Orthanc.
pub async fn next_accession(
    Extension(context): Extension<AuthContext>,
) -> Result<Response, BridgeError> {
    auth::require_staff(&context)?;
    let accession = Bridge::from_setting_file()
        .worklist()
        .next_accession_number()
        .await?;

    Ok(respond::ok(json!({ "accession_number": accession })))
}
