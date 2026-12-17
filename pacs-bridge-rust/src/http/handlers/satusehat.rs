use laravel::axum::body::Bytes;
use laravel::axum::extract::Extension;
use laravel::http::Response;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use std::collections::BTreeSet;

use crate::pacs::Bridge;
use crate::pacs::audit;
use crate::pacs::auth::{self, AuthContext};
use crate::pacs::eresume::{ResumeFilter, ResumeService};
use crate::pacs::error::BridgeError;
use crate::pacs::gizi::{GiziFilter, GiziService};
use crate::pacs::immunization::{ImmunizationFilter, ImmunizationService};
use crate::pacs::hiv::{HivFilter, HivService};
use crate::pacs::medication::MedicationService;
use crate::pacs::prognas::{PrognasFilter, PrognasService};
use crate::pacs::respond;
use crate::pacs::satusehat::{SatusehatConfig, SendOptions};

fn status_counts(items: &[Value]) -> (u64, u64, u64) {
    let mut sent = 0u64;
    let mut failed = 0u64;
    for row in items {
        match row
            .get("satusehat_sync_status")
            .and_then(Value::as_str)
            .unwrap_or("")
        {
            "synced" => sent += 1,
            "error" => failed += 1,
            _ => {}
        }
    }
    let total = items.len() as u64;
    (sent, failed, total.saturating_sub(sent + failed))
}

fn resource_row(key: &str, label: &str, sent: u64, failed: u64, waiting: u64, note: &str) -> Value {
    json!({
        "key": key,
        "label": label,
        "sent": sent,
        "failed": failed,
        "waiting": waiting,
        "total": sent + failed + waiting,
        "note": note,
    })
}

fn medication_resource_counts(records: &[Value], id_field: &str, source: &str) -> (u64, u64, u64) {
    let mut sent = 0u64;
    let mut failed = 0u64;
    let mut waiting = 0u64;
    for row in records {
        let is_statement = row.get("source").and_then(Value::as_str).unwrap_or("") == "rm_digital";
        if (source == "rm_digital") != is_statement {
            continue;
        }
        let has_id = row
            .get(id_field)
            .and_then(Value::as_str)
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false);
        let status = row
            .get("satusehat_sync_status")
            .and_then(Value::as_str)
            .unwrap_or("pending");
        if has_id {
            sent += 1;
        } else if status == "error" {
            failed += 1;
        } else {
            waiting += 1;
        }
    }
    (sent, failed, waiting)
}

/// `GET /satusehat/summary` — ringkasan jumlah resource terkirim/gagal/menunggu per jenis.
pub async fn summary(
    Extension(context): Extension<AuthContext>,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let config = SatusehatConfig::load();
    let eresume_items = ResumeService::new().list(&ResumeFilter::default());
    let prognas_items = PrognasService::new().list(&PrognasFilter::default());
    let immunization_items = ImmunizationService::new().list(&ImmunizationFilter::default());
    let medication_items = MedicationService::new().all_records();
    let hiv_items = HivService::new().list(&HivFilter::default());
    let gizi_items = GiziService::new().list(&GiziFilter::default());

    let (er_sent, er_failed, er_waiting) = status_counts(&eresume_items);
    let (pt_sent, pt_failed, pt_waiting) = status_counts(&prognas_items);
    let (im_sent, im_failed, im_waiting) = status_counts(&immunization_items);
    let (med_sent, med_failed, med_waiting) =
        medication_resource_counts(&medication_items, "satusehat_medication_id", "eresume");
    let (req_sent, req_failed, req_waiting) = medication_resource_counts(
        &medication_items,
        "satusehat_medication_request_id",
        "eresume",
    );
    let (disp_sent, disp_failed, disp_waiting) = medication_resource_counts(
        &medication_items,
        "satusehat_medication_dispense_id",
        "eresume",
    );
    let (stmt_sent, stmt_failed, stmt_waiting) = medication_resource_counts(
        &medication_items,
        "satusehat_medication_statement_id",
        "rm_digital",
    );
    let (hiv_sent, hiv_failed, hiv_waiting) = status_counts(&hiv_items);
    let (gizi_sent, gizi_failed, gizi_waiting) = status_counts(&gizi_items);

    let mut extra_sent = 0u64;
    let mut extra_failed = 0u64;
    let mut extra_waiting = 0u64;
    for row in &eresume_items {
        let status = row
            .get("satusehat_extra_status")
            .and_then(Value::as_str)
            .unwrap_or("");
        let has_any = [
            "satusehat_clinical_impression_id",
            "satusehat_careplan_id",
            "satusehat_questionnaire_response_id",
        ]
        .iter()
        .any(|key| {
            row.get(*key)
                .and_then(Value::as_str)
                .map(|value| !value.trim().is_empty())
                .unwrap_or(false)
        }) || ["satusehat_allergy_ids", "satusehat_procedure_ids", "satusehat_observation_ids"]
            .iter()
            .any(|key| {
                row.get(*key)
                    .and_then(Value::as_array)
                    .map(|items| !items.is_empty())
                    .unwrap_or(false)
            });
        if status == "synced" || has_any {
            extra_sent += 1;
        } else if status == "error" {
            extra_failed += 1;
        } else {
            extra_waiting += 1;
        }
    }

    let imaging_sent = std::fs::read_to_string(crate::pacs::paths::satusehat_state_file())
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|value| value.get("sent").and_then(Value::as_object).map(|map| map.len() as u64))
        .unwrap_or(0);

    let mut mapped = 0u64;
    let mut unmapped = 0u64;
    let mut waiting_kfa = 0u64;
    let mut unmapped_names = BTreeSet::new();
    for row in &medication_items {
        let has_kfa = row.get("has_kfa").and_then(Value::as_bool).unwrap_or(false);
        if has_kfa {
            mapped += 1;
        } else {
            unmapped += 1;
            if let Some(name) = row.get("nama_obat").and_then(Value::as_str) {
                if !name.trim().is_empty() {
                    unmapped_names.insert(name.trim().to_owned());
                }
            }
        }
        if row.get("satusehat_sync_status").and_then(Value::as_str) == Some("waiting_kfa") {
            waiting_kfa += 1;
        }
    }

    let kfa_master = crate::pacs::kfa_master::KfaMasterService::new().status();

    let resources = vec![
        resource_row(
            "composition",
            "Composition (E-Resume)",
            er_sent,
            er_failed,
            er_waiting,
            "Resume Medis Rawat Inap",
        ),
        resource_row(
            "eresume_extra",
            "Resource Tambahan E-Resume",
            extra_sent,
            extra_failed,
            extra_waiting,
            "AllergyIntolerance, ClinicalImpression, CarePlan, Procedure, Observation, QuestionnaireResponse",
        ),
        resource_row(
            "episode_of_care",
            "EpisodeOfCare (Prognas TB)",
            pt_sent,
            pt_failed,
            pt_waiting,
            "Register Pasien TB",
        ),
        resource_row(
            "immunization",
            "Immunization (Imunisasi)",
            im_sent,
            im_failed,
            im_waiting,
            "Pengeluaran vaksin SIMRS",
        ),
        resource_row(
            "medication",
            "Medication",
            med_sent,
            med_failed,
            med_waiting,
            "Obat E-Resume",
        ),
        resource_row(
            "medication_request",
            "MedicationRequest",
            req_sent,
            req_failed,
            req_waiting,
            "Resep obat E-Resume",
        ),
        resource_row(
            "medication_dispense",
            "MedicationDispense",
            disp_sent,
            disp_failed,
            disp_waiting,
            "Penyerahan obat E-Resume",
        ),
        resource_row(
            "medication_statement",
            "MedicationStatement",
            stmt_sent,
            stmt_failed,
            stmt_waiting,
            "Riwayat obat RM Digital",
        ),
        resource_row(
            "hiv_register",
            "Register HIV",
            hiv_sent,
            hiv_failed,
            hiv_waiting,
            "Encounter + Condition HIV (ICD-10 B20-B24)",
        ),
        resource_row(
            "gizi",
            "Instruksi Gizi (NutritionOrder)",
            gizi_sent,
            gizi_failed,
            gizi_waiting,
            "Order diet aktif rawat inap SIMRS",
        ),
        resource_row(
            "imaging_study",
            "ImagingStudy (DICOM Router)",
            imaging_sent,
            0,
            0,
            "Study DICOM terkirim (lihat tab DICOM Router untuk kandidat)",
        ),
    ];

    Ok(respond::ok(json!({
        "generated_at": audit::now_rfc3339(),
        "auto": {
            "enabled": config.enabled,
            "simrs_configured": config.configured(),
        },
        "resources": resources,
        "kfa": {
            "mapped": mapped,
            "unmapped": unmapped,
            "waiting_kfa": waiting_kfa,
            "unmapped_names": unmapped_names.into_iter().collect::<Vec<_>>(),
            "master_available": kfa_master.get("available").and_then(Value::as_bool).unwrap_or(false),
            "master_total": kfa_master.get("total").and_then(Value::as_u64).unwrap_or(0),
            "master_downloaded_at": kfa_master.get("downloaded_at").cloned().unwrap_or_else(|| json!("")),
            "master_file_size": kfa_master.get("file_size").and_then(Value::as_u64).unwrap_or(0),
        },
    })))
}

/// `GET /satusehat/log` — ringkasan log pengiriman SATUSEHAT (per record + event worker).
pub async fn log(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let query = respond::query_map(&request);
    let resource = respond::query_value(&query, "resource").to_lowercase();
    let status = respond::query_value(&query, "status").to_lowercase();
    let search = respond::query_value(&query, "q");
    let limit = respond::query_value(&query, "limit")
        .parse::<usize>()
        .unwrap_or(200)
        .clamp(1, 500);
    let items = crate::pacs::ss_log::recent(&resource, &status, &search, limit);
    let success = items
        .iter()
        .filter(|row| row.get("status").and_then(Value::as_str) == Some("success"))
        .count();
    let failed = items
        .iter()
        .filter(|row| row.get("status").and_then(Value::as_str) == Some("failed"))
        .count();
    Ok(respond::ok(json!({
        "summary": {
            "total": items.len(),
            "success": success,
            "failed": failed,
        },
        "items": items,
    })))
}

/// `GET /satusehat/log/errors?resource=&days=7&limit=12` — log gagal dikelompokkan
/// per pola pesan (jumlah, contoh record, dugaan penyebab, saran).
pub async fn log_errors(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let query = respond::query_map(&request);
    let resource = respond::query_value(&query, "resource").to_lowercase();
    let days = respond::query_value(&query, "days")
        .parse::<u32>()
        .unwrap_or(7)
        .min(365);
    let limit = respond::query_value(&query, "limit")
        .parse::<usize>()
        .unwrap_or(12)
        .clamp(1, 100);
    let items = crate::pacs::ss_log::error_groups(&resource, days, limit);
    let total: u64 = items
        .iter()
        .filter_map(|row| row.get("count").and_then(Value::as_u64))
        .sum();
    Ok(respond::ok(json!({
        "days": days,
        "resource": if resource.is_empty() { "semua".to_owned() } else { resource },
        "groups": items.len(),
        "failed": total,
        "items": items,
    })))
}

/// `GET /satusehat/candidates?days=7` — encounter SIMRS terkirim + study Orthanc yang cocok.
pub async fn candidates(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let query = respond::query_map(&request);
    let days_text = respond::query_value(&query, "days");
    let days = parse_days(Some(days_text.as_str()))?;

    let bridge = Bridge::from_setting_file();
    let report = bridge.satusehat().candidates(days).await?;

    Ok(respond::ok(report.to_value()))
}

/// `POST /satusehat/send` — kirim study terpilih/semua kandidat siap ke DCMROUTER (C-STORE).
pub async fn send(
    Extension(context): Extension<AuthContext>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let data = respond::body_object(&body)?;

    let days_text = respond::text_of(&data, "days");
    let days = parse_days(Some(days_text.as_str()))?;
    let dry_run = data
        .get("dry_run")
        .map(crate::pacs::config::is_truthy)
        .unwrap_or(false);
    let limit = respond::text_of(&data, "limit")
        .parse::<usize>()
        .unwrap_or(0);
    let timeout = respond::text_of(&data, "timeout")
        .parse::<u64>()
        .unwrap_or(120)
        .clamp(10, 600);
    let study_ids = data
        .get("study_ids")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let bridge = Bridge::from_setting_file();
    let dcmrouter = bridge.satusehat().config().dcmrouter_aet.clone();
    let result = bridge
        .satusehat()
        .send(SendOptions {
            days,
            dry_run,
            limit,
            timeout,
            study_ids,
        })
        .await?;

    let mut event = Map::new();
    event.insert("dcmrouter".to_owned(), json!(dcmrouter));
    event.insert("dry_run".to_owned(), json!(dry_run));
    for key in ["sent", "failed", "skipped", "deferred", "matched"] {
        if let Some(value) = result.get("summary").and_then(|summary| summary.get(key)) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "satusehat.send", Some(&event));

    Ok(respond::ok(result))
}

fn parse_days(value: Option<&str>) -> Result<Option<u32>, BridgeError> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let days = value.parse::<u32>().map_err(|_| {
        BridgeError::validation("Parameter days harus angka 1-30.")
    })?;
    if !(1..=30).contains(&days) {
        return Err(BridgeError::validation(
            "Parameter days harus di antara 1-30.",
        ));
    }
    Ok(Some(days))
}
