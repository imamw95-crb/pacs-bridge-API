use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::pacs::Bridge;
use crate::pacs::audit;
use crate::pacs::eresume;
use crate::pacs::error::BridgeError;
use crate::pacs::orthanc::encode;
use crate::pacs::paths;
use crate::pacs::satusehat::{self, SatusehatApi, SatusehatConfig, SimrsRadiologiRow};

const SATUSEHAT_BASE: &str = "https://api-satusehat.kemkes.go.id";
const DEFAULT_AE_TITLE: &str = "MPHGPACS";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RadiologiRecord {
    pub id: u64,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub study_id: String,
    #[serde(default)]
    pub accession_number: String,
    #[serde(default)]
    pub study_date: String,
    #[serde(default)]
    pub study_description: String,
    #[serde(default)]
    pub modality: String,
    #[serde(default)]
    pub rm: String,
    #[serde(default)]
    pub regno: String,
    #[serde(default)]
    pub nama: String,
    #[serde(default)]
    pub encounter_id: String,
    #[serde(default)]
    pub patient_ihs: String,
    #[serde(default)]
    pub dpjp: String,
    #[serde(default)]
    pub dokter_pengirim: String,
    #[serde(default)]
    pub radiografer: String,
    #[serde(default)]
    pub nota: String,
    #[serde(default)]
    pub id_tindakan: String,
    #[serde(default)]
    pub tindakan: String,
    #[serde(default)]
    pub tanggal_periksa: String,
    #[serde(default)]
    pub loinc_code: String,
    #[serde(default)]
    pub loinc_display: String,
    #[serde(default)]
    pub satusehat_service_request_id: String,
    #[serde(default)]
    pub satusehat_sync_status: String,
    #[serde(default)]
    pub satusehat_sync_message: String,
    #[serde(default)]
    pub satusehat_synced_at: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub created_by: String,
    #[serde(default)]
    pub updated_by: String,
    #[serde(default)]
    pub logs: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct RadiologiStore {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    records: Vec<RadiologiRecord>,
}

pub struct RadiologiService {
    path: PathBuf,
}

impl Default for RadiologiService {
    fn default() -> Self {
        Self::new()
    }
}

impl RadiologiService {
    pub fn new() -> Self {
        Self {
            path: paths::radiologi_service_requests_file(),
        }
    }

    fn load(&self) -> RadiologiStore {
        let Ok(raw) = std::fs::read_to_string(&self.path) else {
            return RadiologiStore::default();
        };
        serde_json::from_str::<RadiologiStore>(&raw).unwrap_or_default()
    }

    fn save(&self, store: &RadiologiStore) -> Result<(), BridgeError> {
        paths::ensure_parent(&self.path);
        let json = serde_json::to_string_pretty(store)
            .map_err(|error| BridgeError::internal(format!("Gagal encode data Radiologi: {error}")))?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, format!("{json}\n")).map_err(|_| {
            BridgeError::internal("Tidak bisa menulis data Radiologi (cek izin folder data/)")
        })?;
        if std::fs::rename(&tmp, &self.path).is_err() {
            let _ = std::fs::remove_file(&self.path);
            std::fs::rename(&tmp, &self.path)
                .map_err(|_| BridgeError::internal("Tidak bisa menyimpan data Radiologi"))?;
        }
        Ok(())
    }

    pub fn list(&self) -> Vec<Value> {
        let store = self.load();
        store.records.iter().rev().map(record_value).collect()
    }

    pub fn get(&self, id: u64) -> Option<RadiologiRecord> {
        self.load().records.into_iter().find(|rec| rec.id == id)
    }

    /// Buat `ServiceRequest` untuk study Orthanc yang belum punya ServiceRequest di SATUSEHAT.
    pub async fn auto_sync(
        &self,
        days: u32,
        limit: usize,
        dry_run: bool,
        user: &str,
    ) -> Result<Value, BridgeError> {
        let config = SatusehatConfig::load();
        if !config.configured() {
            return Err(BridgeError::new(
                400,
                "SIMRS_NOT_CONFIGURED",
                "URL, username, dan password SIMRS belum diisi di Pengaturan.",
            ));
        }
        let bridge = Bridge::from_setting_file();
        let report = bridge.satusehat().candidates(Some(days.clamp(1, 30))).await?;
        let mut targets: Vec<_> = report
            .items
            .iter()
            .filter(|item| !item.sent && item.skip_reason.is_empty())
            .collect();
        if limit > 0 && targets.len() > limit {
            targets.truncate(limit);
        }
        let total = targets.len();
        if targets.is_empty() {
            return Ok(json!({
                "from": report.from,
                "to": report.to,
                "dry_run": dry_run,
                "total": 0,
                "synced": 0,
                "failed": 0,
                "results": [],
            }));
        }
        let mut pairs: Vec<(String, String)> = Vec::new();
        for item in &targets {
            let pair = (item.rm.trim().to_owned(), item.study_date.trim().to_owned());
            if !pairs.iter().any(|existing| existing == &pair) {
                pairs.push(pair);
            }
        }
        if dry_run {
            let results: Vec<Value> = targets
                .iter()
                .map(|item| {
                    json!({
                        "action": "dry-run",
                        "study_id": item.study_id,
                        "accession_number": item.accession_number,
                        "rm": item.rm,
                        "study_date": item.study_date,
                        "study_description": item.study_description,
                    })
                })
                .collect();
            return Ok(json!({
                "from": report.from,
                "to": report.to,
                "dry_run": true,
                "total": total,
                "synced": 0,
                "failed": 0,
                "results": results,
            }));
        }
        let (from_dmy, to_dmy) = transaction_window(&targets, &report.from, &report.to);
        let transactions =
            satusehat::simrs_radiologi_transactions(&config, &from_dmy, &to_dmy, &pairs).await?;
        let token = SatusehatApi::from_config(&config)
            .ok_or_else(|| BridgeError::validation("Client ID / Client Secret SATUSEHAT belum diisi."))?
            .token()
            .await
            .map_err(|error| BridgeError::new(502, "SATUSEHAT_TOKEN", error.message))?;
        let org_id = config.org_id.trim().to_owned();
        let ae_title = std::env::var("PACS_RADIOLOGI_AE_TITLE")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_AE_TITLE.to_owned());

        let mut synced = 0usize;
        let mut failed = 0usize;
        let mut results = Vec::new();
        for item in &targets {
            let exam = pick_exam(&transactions, &item.rm, &item.study_date, &item.study_description);
            let modality = study_modality(&bridge, &item.study_id).await;
            let now = audit::now_rfc3339();
            let mut record = self.record_for(item, &now, user);
            record.modality = modality.clone();
            record.encounter_id = item.encounter_id.trim().to_owned();
            record.patient_ihs = item.patient_ihs.trim().to_owned();
            record.dpjp = item.dpjp.trim().to_owned();
            if let Some(exam) = exam {
                record.nota = exam.nota.trim().to_owned();
                record.id_tindakan = exam.id_tindakan.trim().to_owned();
                record.tindakan = exam.tindakan.trim().to_owned();
                record.tanggal_periksa = exam.tanggal_periksa.trim().to_owned();
                record.dokter_pengirim = exam.dokter_pengirim.trim().to_owned();
                record.radiografer = exam.radiografer.trim().to_owned();
                record.regno = if exam.regno.trim().is_empty() {
                    record.regno.clone()
                } else {
                    exam.regno.trim().to_owned()
                };
                if let Some((code, display)) = loinc_for_exam(&record.tindakan) {
                    record.loinc_code = code;
                    record.loinc_display = display;
                }
            }
            let outcome = self
                .sync_record(
                    &config,
                    &token,
                    &org_id,
                    &ae_title,
                    &mut record,
                    user,
                )
                .await;
            let ok = match outcome {
                Ok((id, status, message)) => {
                    record.satusehat_service_request_id = id;
                    record.satusehat_sync_status = status.clone();
                    record.satusehat_sync_message = message.clone();
                    if status == "synced" {
                        record.satusehat_synced_at = audit::now_rfc3339();
                        synced += 1;
                    } else {
                        failed += 1;
                    }
                    record.updated_at = audit::now_rfc3339();
                    record.updated_by = user.to_owned();
                    let log = json!({
                        "ts": audit::now_rfc3339(),
                        "action": "sync",
                        "status": status,
                        "message": message,
                        "service_request_id": record.satusehat_service_request_id,
                        "user": user,
                    });
                    self.persist(&record, log)?;
                    results.push(json!({
                        "id": record.id,
                        "study_id": record.study_id,
                        "accession_number": record.accession_number,
                        "rm": record.rm,
                        "nama": record.nama,
                        "study_description": record.study_description,
                        "tindakan": record.tindakan,
                        "loinc_code": record.loinc_code,
                        "action": status,
                        "service_request_id": record.satusehat_service_request_id,
                        "message": message,
                    }));
                    status == "synced"
                }
                Err(error) => {
                    failed += 1;
                    record.satusehat_sync_status = "error".to_owned();
                    record.satusehat_sync_message = error.clone();
                    record.updated_at = audit::now_rfc3339();
                    record.updated_by = user.to_owned();
                    let log = json!({
                        "ts": audit::now_rfc3339(),
                        "action": "sync",
                        "status": "error",
                        "message": error,
                        "user": user,
                    });
                    self.persist(&record, log)?;
                    results.push(json!({
                        "id": record.id,
                        "study_id": record.study_id,
                        "accession_number": record.accession_number,
                        "rm": record.rm,
                        "nama": record.nama,
                        "study_description": record.study_description,
                        "tindakan": record.tindakan,
                        "loinc_code": record.loinc_code,
                        "action": "error",
                        "message": error,
                    }));
                    false
                }
            };
            let _ = ok;
        }
        Ok(json!({
            "from": report.from,
            "to": report.to,
            "dry_run": false,
            "total": total,
            "synced": synced,
            "failed": failed,
            "results": results,
            "transactions": transactions.len(),
        }))
    }

    fn record_for(
        &self,
        item: &satusehat::Candidate,
        now: &str,
        user: &str,
    ) -> RadiologiRecord {
        let mut store = self.load();
        if let Some(existing) = store
            .records
            .iter_mut()
            .find(|rec| rec.key == item.study_id || rec.accession_number == item.accession_number)
        {
            existing.study_id = item.study_id.clone();
            existing.accession_number = item.accession_number.clone();
            existing.study_date = item.study_date.clone();
            existing.study_description = item.study_description.clone();
            existing.rm = item.rm.clone();
            existing.regno = item.regno.clone();
            existing.nama = item.patient_name.clone();
            return existing.clone();
        }
        store.next_id += 1;
        let id = store.next_id;
        let record = RadiologiRecord {
            id,
            key: item.study_id.clone(),
            study_id: item.study_id.clone(),
            accession_number: item.accession_number.clone(),
            study_date: item.study_date.clone(),
            study_description: item.study_description.clone(),
            modality: String::new(),
            rm: item.rm.clone(),
            regno: item.regno.clone(),
            nama: item.patient_name.clone(),
            encounter_id: item.encounter_id.clone(),
            patient_ihs: item.patient_ihs.clone(),
            dpjp: item.dpjp.clone(),
            dokter_pengirim: String::new(),
            radiografer: String::new(),
            nota: String::new(),
            id_tindakan: String::new(),
            tindakan: String::new(),
            tanggal_periksa: String::new(),
            loinc_code: String::new(),
            loinc_display: String::new(),
            satusehat_service_request_id: String::new(),
            satusehat_sync_status: "pending".to_owned(),
            satusehat_sync_message: String::new(),
            satusehat_synced_at: String::new(),
            created_at: now.to_owned(),
            updated_at: now.to_owned(),
            created_by: user.to_owned(),
            updated_by: user.to_owned(),
            logs: Vec::new(),
        };
        store.records.push(record.clone());
        let _ = self.save(&store);
        record
    }

    fn persist(&self, record: &RadiologiRecord, log: Value) -> Result<(), BridgeError> {
        let mut store = self.load();
        if let Some(item) = store.records.iter_mut().find(|rec| rec.id == record.id) {
            let logs = std::mem::take(&mut item.logs);
            *item = record.clone();
            item.logs = logs;
            item.logs.insert(0, log);
            if item.logs.len() > 50 {
                item.logs.truncate(50);
            }
        } else {
            store.records.push(record.clone());
        }
        self.save(&store)
    }

    async fn sync_record(
        &self,
        config: &SatusehatConfig,
        token: &str,
        org_id: &str,
        ae_title: &str,
        record: &mut RadiologiRecord,
        _user: &str,
    ) -> Result<(String, String, String), String> {
        if org_id.trim().is_empty() {
            return Err("Organization ID SATUSEHAT belum dikonfigurasi.".to_owned());
        }
        if record.accession_number.trim().is_empty() {
            return Err("AccessionNumber DICOM kosong.".to_owned());
        }
        if record.encounter_id.trim().is_empty() || record.patient_ihs.trim().is_empty() {
            return Err(
                "Encounter/Patient IHS belum tersedia untuk study ini (pastikan kunjungan terkirim di monitoring SIMRS).".to_owned(),
            );
        }
        if record.tindakan.trim().is_empty() {
            return Ok((
                String::new(),
                "waiting_exam".to_owned(),
                format!(
                    "Transaksi radiologi SIMRS tidak ditemukan untuk RM {} tanggal {}.",
                    record.rm.trim(),
                    record.study_date.trim()
                ),
            ));
        }
        if record.loinc_code.trim().is_empty() {
            return Ok((
                String::new(),
                "waiting_code".to_owned(),
                format!(
                    "Pemeriksaan \"{}\" belum dipetakan ke kode LOINC.",
                    record.tindakan.trim()
                ),
            ));
        }
        if let Some(existing) = find_service_request(token, &record.accession_number).await {
            return Ok((
                existing.clone(),
                "synced".to_owned(),
                format!(
                    "ServiceRequest sudah ada di SATUSEHAT untuk accession {} (dipakai ulang).",
                    record.accession_number.trim()
                ),
            ));
        }
        let requester_name = if !record.dpjp.trim().is_empty() {
            record.dpjp.trim().to_owned()
        } else {
            record.dokter_pengirim.trim().to_owned()
        };
        let mut requester = json!({ "reference": format!("Organization/{}", org_id.trim()) });
        if let Some((id, display)) =
            eresume::find_practitioner(config, token, org_id, &requester_name)
                .await
                .map_err(|error| error.message)?
        {
            requester = json!({
                "reference": format!("Practitioner/{}", id),
                "display": if display.trim().is_empty() { requester_name.clone() } else { display },
            });
        }
        let mut performer = json!({ "reference": format!("Organization/{}", org_id.trim()) });
        if let Some((id, display)) =
            eresume::find_practitioner(config, token, org_id, record.radiografer.trim())
                .await
                .map_err(|error| error.message)?
        {
            performer = json!({
                "reference": format!("Practitioner/{}", id),
                "display": if display.trim().is_empty() { record.radiografer.trim().to_owned() } else { display },
            });
        }
        let when_iso = wib_datetime_iso(&record.tanggal_periksa, &record.study_date);
        let modality = if record.modality.trim().is_empty() {
            "DX"
        } else {
            record.modality.trim()
        };
        let identifier_value = if record.nota.trim().is_empty() {
            record.id_tindakan.trim().to_owned()
        } else {
            format!("{}-{}", record.nota.trim(), record.id_tindakan.trim())
        };
        let payload = json!({
            "resourceType": "ServiceRequest",
            "identifier": [
                {
                    "system": format!("http://sys-ids.kemkes.go.id/servicerequest/{}", org_id.trim()),
                    "value": identifier_value,
                },
                {
                    "system": format!("http://sys-ids.kemkes.go.id/acsn/{}", org_id.trim()),
                    "type": { "coding": [{ "code": "ACSN", "system": "http://terminology.hl7.org/CodeSystem/v2-0203" }] },
                    "use": "usual",
                    "value": record.accession_number.trim(),
                }
            ],
            "category": [{
                "coding": [{
                    "system": "http://snomed.info/sct",
                    "code": "363679005",
                    "display": "Imaging",
                }]
            }],
            "code": {
                "coding": [{
                    "system": "http://loinc.org",
                    "code": record.loinc_code.trim(),
                    "display": record.loinc_display.trim(),
                }],
                "text": record.tindakan.trim(),
            },
            "subject": { "reference": format!("Patient/{}", record.patient_ihs.trim()) },
            "encounter": { "reference": format!("Encounter/{}", record.encounter_id.trim()) },
            "occurrenceDateTime": when_iso,
            "authoredOn": when_iso,
            "priority": "routine",
            "intent": "original-order",
            "status": "active",
            "requester": requester,
            "performer": [performer],
            "orderDetail": [
                {
                    "coding": [{
                        "system": "http://dicom.nema.org/resources/ontology/DCM",
                        "code": modality,
                    }],
                    "text": format!("Modality Code: {modality}"),
                },
                {
                    "coding": [{
                        "system": "http://sys-ids.kemkes.go.id/ae-title",
                        "code": ae_title,
                    }]
                }
            ],
        });
        let body = serde_json::to_string(&payload)
            .map_err(|error| format!("Gagal encode payload ServiceRequest: {error}"))?;
        let headers = vec![
            ("Authorization".to_owned(), format!("Bearer {token}")),
            ("Accept".to_owned(), "application/json".to_owned()),
            ("Content-Type".to_owned(), "application/json".to_owned()),
        ];
        let url = format!("{SATUSEHAT_BASE}/fhir-r4/v1/ServiceRequest");
        let response = crate::pacs::ss_http::request("POST", &url, &headers, Some(&body), 30)
            .await
            .map_err(|error| format!("Koneksi ke API SATUSEHAT gagal: {error}"))?;
        if !(200..300).contains(&response.status) {
            let message = extract_satusehat_error(&response.body, response.status);
            if message.to_ascii_lowercase().contains("duplicate")
                && let Some(existing) = find_service_request(token, &record.accession_number).await
            {
                return Ok((
                    existing,
                    "synced".to_owned(),
                    "ServiceRequest sudah ada di SATUSEHAT (duplicate) — dipakai ulang.".to_owned(),
                ));
            }
            return Err(message);
        }
        let decoded: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
        let id = decoded
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| "Respons SATUSEHAT tidak memuat ID ServiceRequest.".to_owned())?;
        Ok((
            id,
            "synced".to_owned(),
            "ServiceRequest radiologi berhasil dibuat di SATUSEHAT.".to_owned(),
        ))
    }
}

/// Rentang tanggal transaksi radiologi SIMRS yang dicakup: mengikuti tanggal study
/// (bisa lebih lama dari window monitoring SIMRS), ditambah margin 2 hari.
fn transaction_window(
    targets: &[&satusehat::Candidate],
    fallback_from: &str,
    fallback_to: &str,
) -> (String, String) {
    let mut min: Option<i64> = None;
    let mut max: Option<i64> = None;
    for item in targets {
        if let Some(days) = ymd_to_days(&item.study_date) {
            min = Some(min.map(|value| value.min(days)).unwrap_or(days));
            max = Some(max.map(|value| value.max(days)).unwrap_or(days));
        }
    }
    match (min, max) {
        (Some(min), Some(max)) => (
            days_to_dmy(min - 2),
            days_to_dmy(max + 2),
        ),
        _ => (fallback_from.to_owned(), fallback_to.to_owned()),
    }
}

fn days_to_dmy(days: i64) -> String {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{day:02}/{month:02}/{year:04}")
}

fn record_value(rec: &RadiologiRecord) -> Value {
    json!({
        "id": rec.id,
        "key": rec.key,
        "study_id": rec.study_id,
        "accession_number": rec.accession_number,
        "study_date": rec.study_date,
        "study_description": rec.study_description,
        "modality": rec.modality,
        "rm": rec.rm,
        "regno": rec.regno,
        "nama": rec.nama,
        "encounter_id": rec.encounter_id,
        "patient_ihs": rec.patient_ihs,
        "dpjp": rec.dpjp,
        "dokter_pengirim": rec.dokter_pengirim,
        "radiografer": rec.radiografer,
        "nota": rec.nota,
        "id_tindakan": rec.id_tindakan,
        "tindakan": rec.tindakan,
        "tanggal_periksa": rec.tanggal_periksa,
        "loinc_code": rec.loinc_code,
        "loinc_display": rec.loinc_display,
        "satusehat_service_request_id": rec.satusehat_service_request_id,
        "satusehat_sync_status": rec.satusehat_sync_status,
        "satusehat_sync_message": rec.satusehat_sync_message,
        "satusehat_synced_at": rec.satusehat_synced_at,
        "created_at": rec.created_at,
        "updated_at": rec.updated_at,
        "logs": rec.logs,
    })
}

async fn study_modality(bridge: &Bridge, study_id: &str) -> String {
    let client = bridge.client();
    if let Ok(study) = client.study(study_id).await {
        if let Some(series) = study.get("Series").and_then(Value::as_array) {
            for item in series {
                if let Some(modality) = item
                    .get("MainDicomTags")
                    .and_then(|tags| tags.get("Modality"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    return modality.to_owned();
                }
            }
        }
    }
    "DX".to_owned()
}

async fn find_service_request(token: &str, accession: &str) -> Option<String> {
    let url = format!(
        "{SATUSEHAT_BASE}/fhir-r4/v1/ServiceRequest?identifier={}",
        encode(accession.trim())
    );
    let headers = vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("Accept".to_owned(), "application/json".to_owned()),
    ];
    let response = crate::pacs::ss_http::request("GET", &url, &headers, None, 30)
        .await
        .ok()?;
    if !(200..300).contains(&response.status) {
        return None;
    }
    let value: Value = serde_json::from_str(&response.body).ok()?;
    value
        .get("entry")
        .and_then(Value::as_array)
        .and_then(|entries| entries.first())
        .and_then(|entry| entry.get("resource"))
        .and_then(|resource| resource.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn extract_satusehat_error(body: &str, status: u16) -> String {
    let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let mut messages: Vec<String> = Vec::new();
    if let Some(issues) = value.get("issue").and_then(Value::as_array) {
        for issue in issues {
            let text = issue
                .get("diagnostics")
                .and_then(Value::as_str)
                .or_else(|| {
                    issue
                        .get("details")
                        .and_then(|details| details.get("text"))
                        .and_then(Value::as_str)
                })
                .unwrap_or("")
                .trim();
            if !text.is_empty() {
                messages.push(text.to_owned());
            }
        }
    }
    if messages.is_empty() {
        let trimmed = body.trim();
        let fallback: String = trimmed.chars().take(300).collect();
        if !fallback.is_empty() {
            messages.push(fallback);
        }
    }
    format!(
        "SATUSEHAT HTTP {status}: {}",
        if messages.is_empty() {
            "ServiceRequest radiologi ditolak.".to_owned()
        } else {
            messages.join(" | ")
        }
    )
}

fn pick_exam<'a>(
    rows: &'a [SimrsRadiologiRow],
    rm: &str,
    ymd: &str,
    study_description: &str,
) -> Option<&'a SimrsRadiologiRow> {
    let rm_key = rm.trim().to_uppercase();
    let candidates: Vec<&SimrsRadiologiRow> = rows
        .iter()
        .filter(|row| row.rm.trim().to_uppercase() == rm_key)
        .filter(|row| {
            let row_ymd = row_ymd(row);
            row_ymd
                .as_deref()
                .map(|value| value == ymd || ymd_within_days(value, ymd, 2))
                .unwrap_or(false)
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    if candidates.len() == 1 {
        return candidates.first().copied();
    }
    let desc_tokens = tokens(study_description);
    let mut best: Option<(&SimrsRadiologiRow, i32)> = None;
    for row in candidates {
        let exam_tokens = tokens(&row.tindakan);
        let mut score = 0i32;
        if row_ymd(row).as_deref() == Some(ymd) {
            score += 50;
        }
        for token in &desc_tokens {
            if token.len() >= 3 && exam_tokens.contains(token) {
                score += 10;
            }
        }
        for token in &exam_tokens {
            if token.len() >= 3 && desc_tokens.contains(token) {
                score += 10;
            }
        }
        if best.map(|(_, current)| score > current).unwrap_or(true) {
            best = Some((row, score));
        }
    }
    best.map(|(row, _)| row)
}

fn row_ymd(row: &SimrsRadiologiRow) -> Option<String> {
    let value = row.tanggal_periksa.trim();
    let date_part = value.split(' ').next().unwrap_or(value);
    if date_part.len() >= 10 && date_part.as_bytes().get(4) == Some(&b'-') {
        return Some(date_part[0..10].replace('-', ""));
    }
    let parts: Vec<&str> = date_part.split('/').collect();
    if parts.len() == 3 && parts[0].len() == 2 && parts[1].len() == 2 && parts[2].len() == 4 {
        return Some(format!("{}{}{}", parts[2], parts[1], parts[0]));
    }
    let reg = row.tanggal_reg.trim();
    if reg.len() == 10 && reg.as_bytes().get(4) == Some(&b'-') {
        return Some(reg.replace('-', ""));
    }
    None
}

/// Bandingkan dua tanggal `yyyyMMdd` dalam rentang hari.
pub(crate) fn ymd_within_days(a: &str, b: &str, days: i64) -> bool {
    match (ymd_to_days(a), ymd_to_days(b)) {
        (Some(left), Some(right)) => (left - right).abs() <= days,
        _ => false,
    }
}

fn ymd_to_days(ymd: &str) -> Option<i64> {
    if ymd.len() != 8 {
        return None;
    }
    let year = ymd[0..4].parse::<i64>().ok()?;
    let month = ymd[4..6].parse::<i64>().ok()?;
    let day = ymd[6..8].parse::<i64>().ok()?;
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe - 719468)
}

fn tokens(value: &str) -> Vec<String> {
    value
        .to_uppercase()
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|token| token.len() >= 3)
        .map(str::to_owned)
        .collect()
}

/// Pemetaan nama pemeriksaan SIMRS radiologi ke kode LOINC (mengikuti pemetaan yang
/// dipakai SIMRS saat mengirim ServiceRequest). Bisa ditimpa lewat
/// `data/radiologi-loinc-map.json` (`{"NAMA TINDAKAN": {"code": "...", "display": "..."}}`).
fn loinc_for_exam(name: &str) -> Option<(String, String)> {
    let normalized = normalize_exam(name);
    if let Some(found) = custom_loinc_lookup(&normalized) {
        return Some(found);
    }
    let table: &[(&str, &str, &str)] = &[
        ("THORAX PA", "36572-6", "XR Chest AP"),
        ("THORAX AP", "36572-6", "XR Chest AP"),
        ("VERT LUMBOSACRAL AP LAT", "79371-1", "XR Spine Lumbar and Sacrum GE 2 Views"),
        ("VERT LUMBOSACRAL AP-LAT", "79371-1", "XR Spine Lumbar and Sacrum GE 2 Views"),
        ("URETHRO CYSTOGRAFI", "25020-9", "RF Urinary bladder and Urethra Views W contrast retrograde via urethra"),
        ("PEDIS SINISTRA", "36697-1", "XR Foot - left AP and Lateral"),
        ("MANUS SINISTRA", "38847-0", "XR Hand - left AP and Lateral"),
        ("ANTEBRACHI SIN FILM KECIL", "36660-9", "XR Radius and Ulna - left 2 Views"),
        ("RONTGEN SOFT TISSUE LEHER", "24843-5", "XR Neck Lateral"),
        ("GENU BILATERAL", "26394-7", "XR Knee - bilateral 2 Views"),
        ("GENU DEXTRA", "37745-7", "XR Knee - right AP and Lateral"),
        ("GENU SINISTRA", "36710-2", "XR Knee - left AP and Lateral"),
        ("PELVIS AP", "37622-8", "XR Pelvis AP"),
        ("ABDOMEN AP", "24799-9", "XR Abdomen AP"),
        ("ABDOMEN 2 POSISI", "36641-9", "XR Abdomen 2 Views"),
        ("ABDOMEN 3 POSISI", "94679-8", "XR Chest Single View and Abdomen Supine and Upright and Lateral-decubitus"),
        ("VERT CERVICAL AP LAT", "36669-0", "XR Cervical spine 2 Views"),
        ("VERT CERVICAL AP - LAT", "36669-0", "XR Cervical spine 2 Views"),
        ("ANKLE DEXTRA", "37667-3", "XR Ankle - right AP and Lateral"),
        ("ANKLE SINISTRA", "36685-6", "XR Ankle - left AP and Lateral"),
        ("SHOULDER DEXTRA", "39395-9", "XR Shoulder - right AP internal rotation and AP external rotation"),
        ("SHOULDER SINISTRA", "39328-0", "XR Shoulder - left AP internal rotation and AP external rotation"),
        ("WRIST JOINT SINISTRA", "38860-3", "XR Wrist - left AP and Lateral"),
        ("PEDIS DEXTRA", "37701-0", "XR Foot - right AP and Lateral"),
        ("THORAX AP + LATERAL", "36687-2", "XR Chest AP and Lateral"),
        ("WATER S", "24921-9", "XR Skull Waters"),
        ("FEMUR SIN FILM BESAR", "36654-2", "XR Femur - left 2 Views"),
        ("FEMUR SIN FILM KECIL", "36654-2", "XR Femur - left 2 Views"),
        ("CT - SCAN HEAD", "30799-1", "CT Head WO contrast"),
        ("CT - SCAN SPN CORONAL & AXIAL", "30588-8", "CT Sinuses"),
        ("VERT THORACOLUMBAL", "38123-6", "XR Thoracic and lumbar spine AP and Lateral"),
        ("ELBOW DEXTRA", "36300-2", "XR Elbow - bilateral 3 Views"),
        ("ELBOW SINISTRA", "36672-4", "XR Tibia and Fibula - left 2 Views"),
        ("HIP JOINT SIN", "36704-5", "XR Hip - left AP and Lateral"),
        ("MANUS BILATERAL", "26388-9", "XR Hand - bilateral 2 Views"),
        ("MANUS DEXTRA", "37710-1", "XR Hand - right AP and Lateral"),
        ("CALCANEUS SINISTRA", "48433-7", "XR Calcaneus - bilateral 2 Views"),
    ];
    for (key, code, display) in table {
        if normalized == normalize_exam(key) {
            return Some(((*code).to_owned(), (*display).to_owned()));
        }
    }
    // Heuristik untuk variasi penulisan.
    if normalized.starts_with("THORAX") || normalized.starts_with("CHEST") {
        if normalized.contains("LATERAL") || normalized.contains(" LAT") {
            return Some(("36687-2".to_owned(), "XR Chest AP and Lateral".to_owned()));
        }
        return Some(("36572-6".to_owned(), "XR Chest AP".to_owned()));
    }
    if normalized.starts_with("ABDOMEN") {
        if normalized.contains('3') {
            return Some((
                "94679-8".to_owned(),
                "XR Chest Single View and Abdomen Supine and Upright and Lateral-decubitus".to_owned(),
            ));
        }
        if normalized.contains('2') {
            return Some(("36641-9".to_owned(), "XR Abdomen 2 Views".to_owned()));
        }
        return Some(("24799-9".to_owned(), "XR Abdomen AP".to_owned()));
    }
    None
}

fn custom_loinc_lookup(normalized_name: &str) -> Option<(String, String)> {
    let raw = std::fs::read_to_string(paths::radiologi_loinc_map_file()).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    let map = value.as_object()?;
    for (key, entry) in map {
        if normalize_exam(key) != normalized_name {
            continue;
        }
        let code = entry
            .get("code")
            .and_then(Value::as_str)
            .or_else(|| entry.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())?
            .to_owned();
        let display = entry
            .get("display")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("Radiologi")
            .to_owned();
        return Some((code, display));
    }
    None
}

fn normalize_exam(value: &str) -> String {
    value
        .to_uppercase()
        .replace('.', " ")
        .replace("AP - LAT", "AP LAT")
        .replace("AP-LAT", "AP LAT")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// `tanggal_periksa` SIMRS (`dd/mm/yyyy hh:mm:ss`) → ISO waktu lokal `+07:00`.
fn wib_datetime_iso(value: &str, fallback_ymd: &str) -> String {
    let value = value.trim();
    let (date_part, time_part) = match value.split_once(' ') {
        Some((date, time)) => (date.trim(), time.trim()),
        None => (value, ""),
    };
    let ymd = {
        let parts: Vec<&str> = date_part.split('/').collect();
        if parts.len() == 3 {
            format!("{}-{}-{}", parts[2], parts[1], parts[0])
        } else if date_part.len() >= 10 && date_part.as_bytes().get(4) == Some(&b'-') {
            date_part[0..10].to_owned()
        } else if fallback_ymd.len() == 8 {
            format!("{}-{}-{}", &fallback_ymd[0..4], &fallback_ymd[4..6], &fallback_ymd[6..8])
        } else {
            date_part.to_owned()
        }
    };
    let time = if time_part.is_empty() {
        "00:00:00".to_owned()
    } else if time_part.len() == 5 {
        format!("{time_part}:00")
    } else {
        time_part.to_owned()
    };
    format!("{ymd}T{time}+07:00")
}

#[cfg(test)]
mod tests {
    use super::{days_to_dmy, loinc_for_exam, wib_datetime_iso, ymd_to_days, ymd_within_days};

    #[test]
    fn konversi_tanggal_bulat() {
        assert_eq!(ymd_to_days("19700101"), Some(0));
        assert_eq!(days_to_dmy(0), "01/01/1970");
        assert!(ymd_within_days("20261113", "20261115", 2));
        assert!(!ymd_within_days("20261113", "20261118", 2));
    }

    #[test]
    fn loinc_mapping_pemeriksaan_umum() {
        assert_eq!(
            loinc_for_exam("ABDOMEN AP").map(|(code, _)| code),
            Some("24799-9".to_owned())
        );
        assert_eq!(
            loinc_for_exam("THORAX PA").map(|(code, _)| code),
            Some("36572-6".to_owned())
        );
        assert_eq!(
            loinc_for_exam("THORAX  AP + LATERAL").map(|(code, _)| code),
            Some("36687-2".to_owned())
        );
        assert!(loinc_for_exam("USG ABDOMEN").is_none());
    }

    #[test]
    fn tanggal_periksa_menjadi_iso() {
        assert_eq!(
            wib_datetime_iso("11/12/2026 15:14:00", "20261211"),
            "2026-12-11T15:14:00+07:00"
        );
        assert_eq!(
            wib_datetime_iso("", "20261211"),
            "2026-12-11T00:00:00+07:00"
        );
    }
}
