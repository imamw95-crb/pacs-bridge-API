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
use crate::pacs::nik_not_found::NikNotFoundService;
use crate::pacs::prognas::{PrognasFilter, PrognasService};
use crate::pacs::report::{
    count_fields, date_in_window, eresume_extra_counts, last_days_window,
    medication_resource_counts, penjamin_section, resource_row, sent_study_in_window, status_counts,
};
use crate::pacs::respond;
use crate::pacs::satusehat::{
    EncounterResendService, ResendOptions, ResourceGenerateOptions, ResourceGenerateService,
    ResourceResendItem, ResourceResendOptions, ResourceResendService, SatusehatConfig, SendOptions,
};

/// `GET /satusehat/summary` — ringkasan jumlah resource terkirim/gagal/menunggu per jenis.
pub async fn summary(
    Extension(context): Extension<AuthContext>,
) -> Result<Response, BridgeError> {
    auth::require_staff(&context)?;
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
    let (extra_sent, extra_failed, extra_waiting) = eresume_extra_counts(&eresume_items);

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
        resource_row(
            "nik_not_found",
            "NIK Tidak Ditemukan",
            0,
            NikNotFoundService::new().count() as u64,
            0,
            "Log pasien/nakes yang NIK-nya tak ditemukan (tab Laporan NIK)",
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

/// `GET /satusehat/report?days=30` — laporan persentase terkirim/gagal/menunggu per resource
/// SATUSEHAT dan per penjamin (`eselon` E-Resume, `penjamin` Instruksi Gizi) untuk `days` hari
/// terakhir. Persentase dihitung dari total data (termasuk yang masih menunggu).
pub async fn report(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require_staff(&context)?;
    let query = respond::query_map(&request);
    let days = parse_report_days(&respond::query_value(&query, "days"))?;
    let (year, month, day, _, _, _) = audit::local_parts();
    let (from, to) = last_days_window(days, (year, month, day));

    let eresume_items = ResumeService::new().list(&ResumeFilter {
        tgl_awal: from.clone(),
        tgl_akhir: to.clone(),
        ..Default::default()
    });
    let prognas_items = PrognasService::new().list(&PrognasFilter {
        tgl_awal: from.clone(),
        tgl_akhir: to.clone(),
        ..Default::default()
    });
    let immunization_items = ImmunizationService::new().list(&ImmunizationFilter {
        tgl_awal: from.clone(),
        tgl_akhir: to.clone(),
        ..Default::default()
    });
    let medication_items: Vec<Value> = MedicationService::new()
        .all_records()
        .into_iter()
        .filter(|row| {
            let tanggal = row
                .get("tanggal")
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .or_else(|| row.get("effective_date").and_then(Value::as_str))
                .unwrap_or("");
            date_in_window(tanggal, &from, &to)
        })
        .collect();
    let hiv_items = HivService::new().list(&HivFilter {
        tgl_awal: from.clone(),
        tgl_akhir: to.clone(),
        ..Default::default()
    });
    let gizi_items = GiziService::new().list(&GiziFilter {
        tgl_awal: from.clone(),
        tgl_akhir: to.clone(),
        ..Default::default()
    });

    let (er_sent, er_failed, er_waiting) = status_counts(&eresume_items);
    let (extra_sent, extra_failed, extra_waiting) = eresume_extra_counts(&eresume_items);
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
    let imaging_sent = std::fs::read_to_string(crate::pacs::paths::satusehat_state_file())
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|value| value.get("sent").and_then(Value::as_object).cloned())
        .map(|map| {
            map.values()
                .filter(|entry| sent_study_in_window(entry, &from, &to))
                .count() as u64
        })
        .unwrap_or(0);
    let nik_items = NikNotFoundService::new().list_window(&from, &to);
    let nik_count = nik_items.len() as u64;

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
            "Study DICOM terkirim",
        ),
        resource_row(
            "nik_not_found",
            "NIK Tidak Ditemukan",
            0,
            nik_count,
            0,
            "Log pasien/nakes yang NIK-nya tak ditemukan di MPI/SATUSEHAT",
        ),
    ];

    let sum = |field: &str| -> u64 {
        resources
            .iter()
            .filter(|row| row.get("key").and_then(Value::as_str) != Some("nik_not_found"))
            .filter_map(|row| row.get(field).and_then(Value::as_u64))
            .sum()
    };
    let summary = Value::Object(count_fields(sum("sent"), sum("failed"), sum("waiting")));

    Ok(respond::ok(json!({
        "generated_at": audit::now_rfc3339(),
        "window": {
            "days": days,
            "from": from,
            "to": to,
        },
        "basis": "total",
        "summary": summary,
        "resources": resources,
        "nik_not_found": {
            "count": nik_count,
            "items": nik_items,
        },
        "penjamin": [
            penjamin_section("eresume", "E-Resume (Composition)", "eselon", &eresume_items),
            penjamin_section("gizi", "Instruksi Gizi (NutritionOrder)", "penjamin", &gizi_items),
        ],
    })))
}

fn parse_report_days(value: &str) -> Result<u32, BridgeError> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(30);
    }
    let days = value
        .parse::<u32>()
        .map_err(|_| BridgeError::validation("Parameter days harus angka 1-365."))?;
    if !(1..=365).contains(&days) {
        return Err(BridgeError::validation(
            "Parameter days harus di antara 1-365.",
        ));
    }
    Ok(days)
}

/// `GET /satusehat/log` — ringkasan log pengiriman SATUSEHAT (per record + event worker).
pub async fn log(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require_staff(&context)?;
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
    auth::require_staff(&context)?;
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

/// `GET /satusehat/workers?limit=15` — status worker cron SATUSEHAT dari audit log:
/// event terakhir tiap worker, status, jumlah run, dan usia run terakhir.
pub async fn workers(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require_staff(&context)?;
    let query = respond::query_map(&request);
    let limit = respond::query_value(&query, "limit")
        .parse::<usize>()
        .unwrap_or(15)
        .clamp(1, 50);
    let items = crate::pacs::ss_log::worker_status(limit);
    Ok(respond::ok(json!({
        "total": items.len(),
        "items": items,
    })))
}

/// `GET /satusehat/nik-not-found` — log kegagalan NIK pasien/nakes
/// (`data/nik-not-found.json`), tiap item memuat `no_nik`.
pub async fn nik_not_found(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require_staff(&context)?;
    let query = respond::query_map(&request);
    let days = parse_report_days(&respond::query_value(&query, "days"))?;
    let (year, month, day, _, _, _) = audit::local_parts();
    let (from, to) = last_days_window(days, (year, month, day));
    let service = NikNotFoundService::new();
    let items = service.list_window(&from, &to);
    Ok(respond::ok(json!({
        "window": {
            "days": days,
            "from": from,
            "to": to,
        },
        "count": items.len(),
        "total_all": service.count(),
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

/// `GET /satusehat/encounters/unsent?days=7&jenis=&eselon=` — kunjungan SIMRS yang belum
/// punya ID Encounter (sumber: tombol Kirim Ulang halaman Monitoring SATUSEHAT V2).
pub async fn unsent_encounters(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let query = respond::query_map(&request);
    let days_text = respond::query_value(&query, "days");
    let days = parse_days(Some(days_text.as_str()))?;
    let from = respond::query_value(&query, "from");
    let to = respond::query_value(&query, "to");
    let options = ResendOptions {
        days,
        from: (!from.trim().is_empty()).then_some(from),
        to: (!to.trim().is_empty()).then_some(to),
        jenis: respond::query_value(&query, "jenis"),
        eselon: respond::query_value(&query, "eselon"),
        ..Default::default()
    };
    let service = EncounterResendService::new(SatusehatConfig::load());
    let result = service.unsent(&options).await?;
    Ok(respond::ok(result))
}

/// `POST /satusehat/encounters/resend` — kirim ulang Encounter (bundle SIMRS → SATUSEHAT)
/// untuk regno terpilih atau semua yang belum terkirim pada filter.
pub async fn resend_encounters(
    Extension(context): Extension<AuthContext>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let data = respond::body_object(&body)?;
    let days_text = respond::text_of(&data, "days");
    let days = parse_days(Some(days_text.as_str()))?;
    let from = respond::text_of(&data, "from");
    let to = respond::text_of(&data, "to");
    let limit = respond::text_of(&data, "limit")
        .parse::<usize>()
        .unwrap_or(25);
    let delay_ms = respond::text_of(&data, "delay_ms")
        .parse::<u64>()
        .unwrap_or(1000)
        .min(10_000);
    let dry_run = data
        .get("dry_run")
        .map(crate::pacs::config::is_truthy)
        .unwrap_or(false);
    let regnos = data
        .get("regnos")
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

    let service = EncounterResendService::new(SatusehatConfig::load());
    let result = service
        .resend(ResendOptions {
            days,
            from: (!from.trim().is_empty()).then_some(from),
            to: (!to.trim().is_empty()).then_some(to),
            jenis: respond::text_of(&data, "jenis"),
            eselon: respond::text_of(&data, "eselon"),
            limit,
            dry_run,
            delay_ms,
            regnos,
        })
        .await?;

    let mut event = Map::new();
    event.insert("dry_run".to_owned(), json!(dry_run));
    for key in [
        "total",
        "skipped_cooldown",
        "eligible",
        "selected",
        "sent",
        "already",
        "failed",
        "deferred",
    ] {
        if let Some(value) = result.get("summary").and_then(|summary| summary.get(key)) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "satusehat.resend_encounter", Some(&event));

    Ok(respond::ok(result))
}

/// `GET /satusehat/resources/unsent?days=7&jenis=&eselon=&tipe=` — kunjungan yang resource-nya
/// belum terkirim/gagal per tab Monitoring V2 (`ambil_kunjungan_kirim_ulang`).
pub async fn unsent_resources(
    Extension(context): Extension<AuthContext>,
    request: Request,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let query = respond::query_map(&request);
    let days_text = respond::query_value(&query, "days");
    let days = parse_days(Some(days_text.as_str()))?;
    let from = respond::query_value(&query, "from");
    let to = respond::query_value(&query, "to");
    let options = ResourceResendOptions {
        days,
        from: (!from.trim().is_empty()).then_some(from),
        to: (!to.trim().is_empty()).then_some(to),
        jenis: respond::query_value(&query, "jenis"),
        eselon: respond::query_value(&query, "eselon"),
        tipe: respond::query_value(&query, "tipe"),
        ..Default::default()
    };
    let service = ResourceResendService::new(SatusehatConfig::load());
    let result = service.unsent(&options).await?;
    Ok(respond::ok(result))
}

/// `POST /satusehat/resources/resend` — kirim ulang resource belum terkirim (tab Monitoring V2:
/// Encounter/condition/.../Obat) untuk pilihan `items` atau semua sesuai filter.
pub async fn resend_resources(
    Extension(context): Extension<AuthContext>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let data = respond::body_object(&body)?;
    let days_text = respond::text_of(&data, "days");
    let days = parse_days(Some(days_text.as_str()))?;
    let from = respond::text_of(&data, "from");
    let to = respond::text_of(&data, "to");
    let limit = respond::text_of(&data, "limit")
        .parse::<usize>()
        .unwrap_or(25);
    let delay_ms = respond::text_of(&data, "delay_ms")
        .parse::<u64>()
        .unwrap_or(1000)
        .min(10_000);
    let dry_run = data
        .get("dry_run")
        .map(crate::pacs::config::is_truthy)
        .unwrap_or(false);
    let allow_encounter = data
        .get("buat_encounter")
        .map(crate::pacs::config::is_truthy)
        .unwrap_or(false);
    let items = parse_resource_items(&data);

    let service = ResourceResendService::new(SatusehatConfig::load());
    let result = service
        .resend(ResourceResendOptions {
            days,
            from: (!from.trim().is_empty()).then_some(from),
            to: (!to.trim().is_empty()).then_some(to),
            jenis: respond::text_of(&data, "jenis"),
            eselon: respond::text_of(&data, "eselon"),
            tipe: respond::text_of(&data, "tipe"),
            limit,
            dry_run,
            delay_ms,
            allow_encounter,
            items,
        })
        .await?;

    let mut event = Map::new();
    event.insert("dry_run".to_owned(), json!(dry_run));
    if let Some(tipe) = result.get("tipe") {
        event.insert("tipe".to_owned(), tipe.clone());
    }
    for key in [
        "total",
        "skipped_cooldown",
        "deferred_no_encounter",
        "eligible",
        "selected",
        "sent",
        "warning",
        "failed",
        "deferred",
    ] {
        if let Some(value) = result.get("summary").and_then(|summary| summary.get(key)) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "satusehat.resend_resource", Some(&event));

    Ok(respond::ok(result))
}

/// `POST /satusehat/resources/generate` — tombol **Generate Data** tab resource Monitoring V2:
/// siapkan baris lokal `tra_*_satusehat` per kunjungan tanpa mengirim resource.
pub async fn generate_resources(
    Extension(context): Extension<AuthContext>,
    body: Bytes,
) -> Result<Response, BridgeError> {
    auth::require_admin(&context)?;
    let data = respond::body_object(&body)?;
    let days_text = respond::text_of(&data, "days");
    let days = parse_days(Some(days_text.as_str()))?;
    let from = respond::text_of(&data, "from");
    let to = respond::text_of(&data, "to");
    let limit = respond::text_of(&data, "limit")
        .parse::<usize>()
        .unwrap_or(25);
    let delay_ms = respond::text_of(&data, "delay_ms")
        .parse::<u64>()
        .unwrap_or(1000)
        .min(10_000);
    let dry_run = data
        .get("dry_run")
        .map(crate::pacs::config::is_truthy)
        .unwrap_or(false);
    let items = parse_resource_items(&data);

    let service = ResourceGenerateService::new(SatusehatConfig::load());
    let result = service
        .generate(ResourceGenerateOptions {
            days,
            from: (!from.trim().is_empty()).then_some(from),
            to: (!to.trim().is_empty()).then_some(to),
            jenis: respond::text_of(&data, "jenis"),
            eselon: respond::text_of(&data, "eselon"),
            tipe: respond::text_of(&data, "tipe"),
            mode: respond::text_of(&data, "mode"),
            limit,
            dry_run,
            delay_ms,
            items,
        })
        .await?;

    let mut event = Map::new();
    event.insert("dry_run".to_owned(), json!(dry_run));
    if let Some(value) = result.get("tipe") {
        event.insert("tipe".to_owned(), value.clone());
    }
    if let Some(value) = result.get("mode") {
        event.insert("mode".to_owned(), value.clone());
    }
    for key in [
        "total",
        "skipped_cooldown",
        "eligible",
        "selected",
        "generated",
        "warning",
        "failed",
        "deferred",
    ] {
        if let Some(value) = result.get("summary").and_then(|summary| summary.get(key)) {
            event.insert(key.to_owned(), value.clone());
        }
    }
    audit::event(&context.actor(None), "satusehat.generate_resource", Some(&event));

    Ok(respond::ok(result))
}

fn parse_resource_items(data: &Map<String, Value>) -> Vec<ResourceResendItem> {
    data.get("items")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let tipe = row
                        .get("tipe")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("")
                        .to_owned();
                    let regno = row
                        .get("regno")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("")
                        .to_owned();
                    if tipe.is_empty() || regno.is_empty() {
                        None
                    } else {
                        Some(ResourceResendItem { tipe, regno })
                    }
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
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
