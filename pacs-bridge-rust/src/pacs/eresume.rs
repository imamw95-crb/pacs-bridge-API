use std::collections::HashSet;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::pacs::audit;
use crate::pacs::encounter;
use crate::pacs::error::BridgeError;
use crate::pacs::orthanc::encode;
use crate::pacs::paths;
use crate::pacs::patient_resolver::{self, PatientLookupError, PatientResolveInput};
use crate::pacs::practitioner_map::PractitionerMapService;
use crate::pacs::nik_not_found::NikNotFoundService;
use crate::pacs::prognas::extract_fhir_error;
use crate::pacs::satusehat::{self, SatusehatApi, SatusehatConfig};

const SATUSEHAT_BASE: &str = "https://api-satusehat.kemkes.go.id";
const COMPOSITION_PROFILE: &str =
    "https://fhir.kemkes.go.id/r4/StructureDefinition/Composition";
const DOCUMENT_STATUS_EXT: &str =
    "https://fhir.kemkes.go.id/r4/StructureDefinition/DocumentStatus";
const LOINC_SYSTEM: &str = "http://loinc.org";
const KEMKES_TERMINOLOGY: &str = "http://terminology.kemkes.go.id";
const RESUME_TYPE_CODE: &str = "34105-7";
const RESUME_TYPE_DISPLAY: &str = "Hospital Discharge summary";
const RESUME_CATEGORY_CODE: &str = "LP173421-1";
const RESUME_CATEGORY_DISPLAY: &str = "Report";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ResumeDetail {
    #[serde(default)]
    pub riwayat_penyakit: String,
    #[serde(default)]
    pub komorbid: String,
    #[serde(default)]
    pub indikasi: String,
    #[serde(default)]
    pub pemeriksaan_fisik: String,
    #[serde(default)]
    pub pemeriksaan_penunjang: String,
    #[serde(default)]
    pub diagnosa_utama: String,
    #[serde(default)]
    pub icd10_utama: String,
    #[serde(default)]
    pub diagnosa_sekunder: Vec<Value>,
    #[serde(default)]
    pub tindakan: Vec<Value>,
    #[serde(default)]
    pub alergi: String,
    #[serde(default)]
    pub diet: String,
    #[serde(default)]
    pub instruksi: String,
    #[serde(default)]
    pub segera_kembali: String,
    #[serde(default)]
    pub kondisi_keluar: String,
    #[serde(default)]
    pub tensi: String,
    #[serde(default)]
    pub nadi: String,
    #[serde(default)]
    pub bb: String,
    #[serde(default)]
    pub suhu: String,
    #[serde(default)]
    pub nafas: String,
    #[serde(default)]
    pub alasan_pulang: String,
    #[serde(default)]
    pub tindak_lanjut: String,
    #[serde(default)]
    pub tgl_kontrol: String,
    #[serde(default)]
    pub jam_kontrol: String,
}

impl ResumeDetail {
    pub fn has_content(&self) -> bool {
        !self.riwayat_penyakit.trim().is_empty()
            || !self.pemeriksaan_fisik.trim().is_empty()
            || !self.pemeriksaan_penunjang.trim().is_empty()
            || !self.diagnosa_utama.trim().is_empty()
            || !self.icd10_utama.trim().is_empty()
            || !self.diagnosa_sekunder.is_empty()
            || !self.tindakan.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ResumeRecord {
    pub id: u64,
    #[serde(default)]
    pub resume_id: String,
    #[serde(default)]
    pub regno: String,
    #[serde(default)]
    pub rm: String,
    #[serde(default)]
    pub nama: String,
    #[serde(default)]
    pub dpjp: String,
    #[serde(default)]
    pub tempat_tidur: String,
    #[serde(default)]
    pub eselon: String,
    #[serde(default)]
    pub tgl_masuk: String,
    #[serde(default)]
    pub tgl_keluar: String,
    #[serde(default)]
    pub tanggal: String,
    #[serde(default)]
    pub tanggal_sort: String,
    #[serde(default)]
    pub verif: bool,
    #[serde(default)]
    pub ttd: String,
    #[serde(default)]
    pub tgl_verif: String,
    #[serde(default)]
    pub diagnosa: String,
    #[serde(default)]
    pub detail: ResumeDetail,
    #[serde(default)]
    pub satusehat_composition_id: String,
    #[serde(default)]
    pub satusehat_composition_status: String,
    #[serde(default)]
    pub satusehat_patient_id: String,
    #[serde(default)]
    pub satusehat_encounter_id: String,
    #[serde(default)]
    pub satusehat_practitioner_id: String,
    #[serde(default)]
    pub satusehat_condition_ids: Vec<String>,
    #[serde(default)]
    pub satusehat_sync_status: String,
    #[serde(default)]
    pub satusehat_sync_message: String,
    #[serde(default)]
    pub satusehat_bridge_status: String,
    #[serde(default)]
    pub satusehat_bridge_http_status: u16,
    #[serde(default)]
    pub satusehat_bridge_message: String,
    #[serde(default)]
    pub satusehat_bridge_logged_at: String,
    #[serde(default)]
    pub satusehat_synced_at: String,
    #[serde(default)]
    pub satusehat_allergy_ids: Vec<String>,
    #[serde(default)]
    pub satusehat_clinical_impression_id: String,
    #[serde(default)]
    pub satusehat_careplan_id: String,
    #[serde(default)]
    pub satusehat_procedure_ids: Vec<String>,
    #[serde(default)]
    pub satusehat_observation_ids: Vec<String>,
    #[serde(default)]
    pub satusehat_questionnaire_response_id: String,
    #[serde(default)]
    pub satusehat_extra_status: String,
    #[serde(default)]
    pub satusehat_extra_message: String,
    #[serde(default)]
    pub satusehat_extra_synced_at: String,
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

impl ResumeRecord {
    pub fn is_final(&self) -> bool {
        self.verif || self.ttd.trim().eq_ignore_ascii_case("sudah")
    }

    fn icd_codes(&self) -> Vec<String> {
        self.icd_code_pairs()
            .into_iter()
            .map(|(code, _)| code)
            .collect()
    }

    pub(crate) fn icd_code_pairs(&self) -> Vec<(String, String)> {
        let mut pairs: Vec<(String, String)> = Vec::new();
        let mut push = |raw: &str, display: &str| {
            for part in raw.split([',', ';', ' ', '#']) {
                let part = part.trim();
                if part.is_empty() {
                    continue;
                }
                for code in encounter::split_concatenated_codes(part) {
                    let wanted = normalize_code(&code);
                    if wanted.is_empty() {
                        continue;
                    }
                    if let Some((_, existing_display)) = pairs
                        .iter_mut()
                        .find(|(item, _)| normalize_code(item) == wanted)
                    {
                        if existing_display.trim().is_empty() && !display.trim().is_empty() {
                            *existing_display = display.trim().to_owned();
                        }
                        continue;
                    }
                    pairs.push((wanted, display.trim().to_owned()));
                }
            }
        };
        push(&self.detail.icd10_utama, &self.detail.diagnosa_utama);
        for item in &self.detail.diagnosa_sekunder {
            if let Some(code) = item.get("icd10").and_then(Value::as_str) {
                let name = item
                    .get("nama")
                    .and_then(Value::as_str)
                    .or_else(|| item.get("diagnosa").and_then(Value::as_str))
                    .unwrap_or("");
                push(code, name);
            }
        }
        push(&self.diagnosa, "");
        pairs
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ResumeStore {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    records: Vec<ResumeRecord>,
}

#[derive(Debug, Clone, Default)]
pub struct ResumeFilter {
    pub tgl_awal: String,
    pub tgl_akhir: String,
    pub status_sync: String,
    pub ttd: String,
    pub search: String,
}

pub struct ResumeService {
    path: PathBuf,
}

/// Pilih record yang perlu disinkronkan dalam rentang tanggal, dengan record `pending` didahulukan.
/// Record `error` non-permanen (mis. Encounter SATUSEHAT belum tersedia) akan dicoba ulang tiap jam,
/// jadi tanpa urutan ini record tersebut selalu menghabiskan jatah `limit` dan menahan record baru.
fn auto_sync_target_ids(
    records: &[ResumeRecord],
    from_ymd: &str,
    to_ymd: &str,
    limit: usize,
) -> Vec<u64> {
    let mut targets: Vec<(u8, u64)> = records
        .iter()
        .filter(|rec| {
            rec.tanggal.as_str() >= from_ymd
                && rec.tanggal.as_str() <= to_ymd
                && !(rec.satusehat_sync_status == "error"
                    && crate::pacs::retry::is_permanent_error(&rec.satusehat_sync_message))
                && (rec.satusehat_sync_status != "synced"
                    || rec.satusehat_composition_id.trim().is_empty()
                    || rec.satusehat_synced_at.as_str() < rec.updated_at.as_str())
        })
        .map(|rec| (u8::from(rec.satusehat_sync_status == "error"), rec.id))
        .collect();
    targets.sort_by_key(|(priority, id)| (*priority, *id));
    let mut ids: Vec<u64> = targets.into_iter().map(|(_, id)| id).collect();
    if limit > 0 && ids.len() > limit {
        ids.truncate(limit);
    }
    ids
}

impl Default for ResumeService {
    fn default() -> Self {
        Self::new()
    }
}

impl ResumeService {
    pub fn new() -> Self {
        Self {
            path: paths::eresume_file(),
        }
    }

    fn load(&self) -> ResumeStore {
        let Ok(raw) = std::fs::read_to_string(&self.path) else {
            return ResumeStore::default();
        };
        serde_json::from_str::<ResumeStore>(&raw).unwrap_or_default()
    }

    fn save(&self, store: &ResumeStore) -> Result<(), BridgeError> {
        paths::ensure_parent(&self.path);
        let json = serde_json::to_string_pretty(store).map_err(|error| {
            BridgeError::internal(format!("Gagal encode data E-Resume: {error}"))
        })?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, format!("{json}\n")).map_err(|_| {
            BridgeError::internal("Tidak bisa menulis data E-Resume (cek izin folder data/)")
        })?;
        if std::fs::rename(&tmp, &self.path).is_err() {
            let _ = std::fs::remove_file(&self.path);
            std::fs::rename(&tmp, &self.path).map_err(|_| {
                BridgeError::internal("Tidak bisa menyimpan data E-Resume")
            })?;
        }
        Ok(())
    }

    pub fn list(&self, filter: &ResumeFilter) -> Vec<Value> {
        let store = self.load();
        let search = filter.search.trim().to_lowercase();
        let status_map = match filter.status_sync.trim().to_lowercase().as_str() {
            "belum" | "pending" => "pending",
            "terkirim" | "synced" => "synced",
            "gagal" | "error" => "error",
            "syncing" => "syncing",
            _ => "",
        };
        let mut records: Vec<&ResumeRecord> = store
            .records
            .iter()
            .filter(|rec| {
                if !filter.tgl_awal.is_empty() && rec.tanggal.as_str() < filter.tgl_awal.as_str() {
                    return false;
                }
                if !filter.tgl_akhir.is_empty() && rec.tanggal.as_str() > filter.tgl_akhir.as_str() {
                    return false;
                }
                if !status_map.is_empty() && rec.satusehat_sync_status != status_map {
                    return false;
                }
                if !filter.ttd.is_empty()
                    && !rec.ttd.eq_ignore_ascii_case(filter.ttd.trim())
                {
                    return false;
                }
                if !search.is_empty() {
                    let hay = format!(
                        "{} {} {} {} {} {}",
                        rec.rm, rec.regno, rec.nama, rec.dpjp, rec.diagnosa, rec.tempat_tidur
                    )
                    .to_lowercase();
                    if !hay.contains(&search) {
                        return false;
                    }
                }
                true
            })
            .collect();
        records.sort_by(|a, b| {
            (b.tanggal.as_str(), b.id).cmp(&(a.tanggal.as_str(), a.id))
        });
        records.into_iter().map(record_value).collect()
    }

    pub fn get(&self, id: u64) -> Option<ResumeRecord> {
        self.load().records.into_iter().find(|rec| rec.id == id)
    }

    /// Peta `REGNO` (huruf besar) → `eselon`/penjamin dari E-Resume, untuk melengkapi log NIK.
    pub fn eselon_by_regno(&self) -> std::collections::HashMap<String, String> {
        let mut map = std::collections::HashMap::new();
        for record in self.load().records {
            let regno = record.regno.trim().to_uppercase();
            let eselon = record.eselon.trim().to_owned();
            if regno.is_empty() || eselon.is_empty() {
                continue;
            }
            map.entry(regno).or_insert(eselon);
        }
        map
    }

    /// Cari E-Resume dengan Encounter SATUSEHAT untuk Regno yang sama (dipakai fallback Immunization).
    pub fn find_encounter_by_regno(&self, regno: &str) -> Option<ResumeRecord> {
        let key = regno.trim();
        if key.is_empty() {
            return None;
        }
        self.load()
            .records
            .into_iter()
            .rev()
            .find(|rec| {
                rec.regno.trim().eq_ignore_ascii_case(key)
                    && !rec.satusehat_encounter_id.trim().is_empty()
            })
    }

    pub async fn fetch_from_simrs(
        &self,
        from_ymd: &str,
        to_ymd: &str,
        with_detail: bool,
        user: &str,
    ) -> Result<Value, BridgeError> {
        let from_ymd = normalize_ymd(from_ymd);
        let to_ymd = normalize_ymd(to_ymd);
        if from_ymd.is_empty() || to_ymd.is_empty() {
            return Err(BridgeError::validation(
                "Tanggal awal dan akhir harus diisi (format YYYY-MM-DD).",
            ));
        }
        let from_dmy = ymd_to_dmy(&from_ymd);
        let to_dmy = ymd_to_dmy(&to_ymd);
        let config = SatusehatConfig::load();
        let raw_rows = satusehat::simrs_eresume_rows(&config, &from_dmy, &to_dmy).await?;

        let now = audit::now_rfc3339();
        let mut store = self.load();
        let mut inserted = 0usize;
        let mut updated = 0usize;
        let mut skipped = 0usize;
        let mut seen = HashSet::new();
        let mut targets: Vec<u64> = Vec::new();

        for raw in &raw_rows {
            let Some(row) = parse_resume_row(raw) else {
                skipped += 1;
                continue;
            };
            if !seen.insert(row.resume_id.clone()) {
                continue;
            }
            if let Some(existing) = store
                .records
                .iter_mut()
                .find(|rec| rec.resume_id == row.resume_id)
            {
                let changed = apply_row(existing, &row);
                if changed {
                    existing.updated_at = now.clone();
                    existing.updated_by = user.to_owned();
                    if existing.satusehat_sync_status == "synced" {
                        existing.satusehat_sync_status = "pending".to_owned();
                        existing.satusehat_sync_message =
                            "Data SIMRS berubah — perlu sinkron ulang.".to_owned();
                    }
                    updated += 1;
                }
                targets.push(existing.id);
                continue;
            }

            store.next_id += 1;
            let id = store.next_id;
            let mut record = ResumeRecord {
                id,
                resume_id: row.resume_id.clone(),
                satusehat_sync_status: "pending".to_owned(),
                created_at: now.clone(),
                updated_at: now.clone(),
                created_by: user.to_owned(),
                updated_by: user.to_owned(),
                ..ResumeRecord::default()
            };
            apply_row(&mut record, &row);
            store.records.push(record);
            targets.push(id);
            inserted += 1;
        }
        self.save(&store)?;

        let mut detail_fetched = 0usize;
        let mut detail_failed = 0usize;
        if with_detail {
            for id in targets.into_iter().take(50) {
                let Some(record) = store.records.iter().find(|rec| rec.id == id).cloned()
                else {
                    continue;
                };
                if record.detail.has_content() {
                    continue;
                }
                match satusehat::simrs_eresume_detail_html(&config, &record.resume_id).await {
                    Ok(html) => {
                        if let Some(item) = store.records.iter_mut().find(|rec| rec.id == id) {
                            item.detail = parse_resume_detail(&html);
                            item.updated_at = now.clone();
                            item.updated_by = user.to_owned();
                            detail_fetched += 1;
                        }
                    }
                    Err(_) => detail_failed += 1,
                }
            }
            self.save(&store)?;
        }

        Ok(json!({
            "success": true,
            "from": from_dmy,
            "to": to_dmy,
            "fetched": raw_rows.len(),
            "inserted": inserted,
            "updated": updated,
            "skipped": skipped,
            "detail_fetched": detail_fetched,
            "detail_failed": detail_failed,
        }))
    }

    pub async fn fetch_detail(&self, id: u64, user: &str) -> Result<ResumeRecord, BridgeError> {
        let Some(record) = self.get(id) else {
            return Err(BridgeError::not_found(
                "NOT_FOUND",
                "Data E-Resume tidak ditemukan.",
            ));
        };
        let config = SatusehatConfig::load();
        let html = satusehat::simrs_eresume_detail_html(&config, &record.resume_id).await?;
        let detail = parse_resume_detail(&html);
        let mut store = self.load();
        if let Some(item) = store.records.iter_mut().find(|rec| rec.id == id) {
            item.detail = detail;
            item.updated_at = audit::now_rfc3339();
            item.updated_by = user.to_owned();
            if item.satusehat_sync_status == "synced" {
                item.satusehat_sync_status = "pending".to_owned();
                item.satusehat_sync_message =
                    "Detail E-Resume diperbarui — perlu sinkron ulang.".to_owned();
            }
            let out = item.clone();
            self.save(&store)?;
            return Ok(out);
        }
        Err(BridgeError::not_found(
            "NOT_FOUND",
            "Data E-Resume tidak ditemukan.",
        ))
    }

    fn set_sync_state(
        &self,
        id: u64,
        status: &str,
        message: &str,
        user: &str,
    ) -> Result<(), BridgeError> {
        let mut store = self.load();
        if let Some(record) = store.records.iter_mut().find(|rec| rec.id == id) {
            record.satusehat_sync_status = status.to_owned();
            record.satusehat_sync_message = message.to_owned();
            record.updated_at = audit::now_rfc3339();
            record.updated_by = user.to_owned();
        }
        self.save(&store)
    }

    fn persist_after_sync(&self, record: &ResumeRecord, log: Value) -> Result<(), BridgeError> {
        let mut store = self.load();
        if let Some(item) = store.records.iter_mut().find(|rec| rec.id == record.id) {
            *item = record.clone();
            item.logs.insert(0, log);
            if item.logs.len() > 50 {
                item.logs.truncate(50);
            }
        }
        self.save(&store)
    }

    pub async fn sync(&self, id: u64, user: &str) -> Result<Value, BridgeError> {
        let Some(mut record) = self.get(id) else {
            return Err(BridgeError::not_found(
                "NOT_FOUND",
                "Data E-Resume tidak ditemukan.",
            ));
        };
        let config = SatusehatConfig::load();
        self.set_sync_state(id, "syncing", "", user)?;
        let prior_action = if record.satusehat_composition_id.trim().is_empty() {
            "POST"
        } else {
            "PUT"
        };

        match sync_record(&config, &mut record).await {
            Ok(hit) => {
                let log = json!({
                    "ts": audit::now_rfc3339(),
                    "action": hit.action,
                    "http_status": hit.http_status,
                    "success": true,
                    "message": hit.message,
                    "composition_id": hit.id,
                    "extra_status": hit.extra_status,
                    "extra_message": hit.extra_message,
                    "user": user,
                });
                record.satusehat_composition_id = hit.id.clone();
                record.satusehat_sync_status = "synced".to_owned();
                record.satusehat_sync_message = hit.message.clone();
                record.satusehat_synced_at = audit::now_rfc3339();
                record.satusehat_extra_status = hit.extra_status.clone();
                record.satusehat_extra_message = hit.extra_message.clone();
                record.satusehat_extra_synced_at = audit::now_rfc3339();
                record.updated_at = audit::now_rfc3339();
                record.updated_by = user.to_owned();
                self.persist_after_sync(&record, log)?;
                Ok(json!({
                    "success": true,
                    "status": "synced",
                    "message": record.satusehat_sync_message,
                    "composition_id": record.satusehat_composition_id,
                    "composition_status": record.satusehat_composition_status,
                    "http_status": hit.http_status,
                    "action": hit.action,
                    "extra_status": record.satusehat_extra_status,
                    "extra_message": record.satusehat_extra_message,
                    "extra": hit.extra_summary,
                    "record": record_value(&record),
                }))
            }
            Err((http_status, message)) => {
                let log = json!({
                    "ts": audit::now_rfc3339(),
                    "action": prior_action,
                    "http_status": http_status,
                    "success": false,
                    "message": message,
                    "composition_id": record.satusehat_composition_id,
                    "user": user,
                });
                record.satusehat_sync_status = "error".to_owned();
                record.satusehat_sync_message = message.clone();
                record.updated_at = audit::now_rfc3339();
                record.updated_by = user.to_owned();
                self.persist_after_sync(&record, log)?;
                Ok(json!({
                    "success": false,
                    "status": "error",
                    "message": message,
                    "http_status": http_status,
                    "record": record_value(&record),
                }))
            }
        }
    }

    pub async fn create_encounter(
        &self,
        id: u64,
        user: &str,
        dry_run: bool,
    ) -> Result<Value, BridgeError> {
        let Some(mut record) = self.get(id) else {
            return Err(BridgeError::not_found(
                "NOT_FOUND",
                "Data E-Resume tidak ditemukan.",
            ));
        };
        if !record.satusehat_encounter_id.trim().is_empty() {
            return Ok(json!({
                "success": true,
                "action": "already-set",
                "encounter_id": record.satusehat_encounter_id,
                "condition_ids": record.satusehat_condition_ids,
                "message": "Encounter SATUSEHAT sudah tercatat pada E-Resume ini.",
                "record": record_value(&record),
            }));
        }
        if let Err(message) = encounter_date_eligible(&record) {
            if dry_run {
                return Ok(json!({
                    "success": true,
                    "action": "deferred",
                    "deferred": true,
                    "message": message,
                    "record": record_value(&record),
                }));
            }
            return Ok(json!({
                "success": false,
                "action": "deferred",
                "deferred": true,
                "message": message,
                "record": record_value(&record),
            }));
        }
        match self.create_encounter_inner(&mut record, dry_run).await {
            Ok(result) => {
                if !dry_run {
                    let success = result
                        .get("success")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    let http_status = result
                        .get("http_status")
                        .and_then(Value::as_u64)
                        .unwrap_or(record.satusehat_bridge_http_status as u64)
                        as u16;
                    let bridge_status = record.satusehat_bridge_status.clone();
                    let bridge_message = record.satusehat_bridge_message.clone();
                    let log = json!({
                        "ts": audit::now_rfc3339(),
                        "action": if success { "create-encounter" } else { "bridge-patient" },
                        "http_status": http_status,
                        "bridge_status": bridge_status,
                        "operation_outcome": bridge_message,
                        "success": success,
                        "message": result.get("message").and_then(Value::as_str).unwrap_or(""),
                        "encounter_id": result.get("encounter_id").cloned().unwrap_or(Value::Null),
                        "condition_ids": result.get("condition_ids").cloned().unwrap_or(Value::Null),
                        "user": user,
                    });
                    record.updated_at = audit::now_rfc3339();
                    record.updated_by = user.to_owned();
                    self.persist_after_sync(&record, log)?;
                }
                Ok(result)
            }
            Err(error) => {
                if !dry_run {
                    record.satusehat_sync_status = "error".to_owned();
                    record.satusehat_sync_message = error.message.clone();
                    record.updated_at = audit::now_rfc3339();
                    record.updated_by = user.to_owned();
                    let log = json!({
                        "ts": audit::now_rfc3339(),
                        "action": "create-encounter",
                        "http_status": error.status,
                        "success": false,
                        "message": error.message,
                        "user": user,
                    });
                    let _ = self.persist_after_sync(&record, log);
                }
                Err(error)
            }
        }
    }

    pub async fn create_missing_encounters(
        &self,
        ids: &[u64],
        limit: usize,
        dry_run: bool,
        user: &str,
    ) -> Result<Value, BridgeError> {
        let store = self.load();
        let mut targets: Vec<u64> = if !ids.is_empty() {
            ids.to_vec()
        } else {
            store
                .records
                .iter()
                .filter(|rec| {
                    rec.satusehat_encounter_id.trim().is_empty()
                        && rec.satusehat_sync_status != "synced"
                        && !matches!(
                            rec.satusehat_bridge_status.as_str(),
                            "INVALID_NIK" | "INCOMPLETE_DEMOGRAPHICS" | "NIK_NOT_FOUND_MPI"
                        )
                        && encounter_date_eligible(rec).is_ok()
                })
                .map(|rec| rec.id)
                .collect()
        };
        if limit > 0 && targets.len() > limit {
            targets.truncate(limit);
        }
        let mut created = 0usize;
        let mut reused = 0usize;
        let mut failed = 0usize;
        let mut results = Vec::new();
        for id in targets {
            let Some(rec) = self.get(id) else {
                continue;
            };
            match self.create_encounter(id, user, dry_run).await {
                Ok(result) => {
                    let action = result
                        .get("action")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let success = result
                        .get("success")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if success {
                        match action.as_str() {
                            "created" => created += 1,
                            "dry-run-create" | "dry-run-existing" => {}
                            _ => reused += 1,
                        }
                    } else {
                        failed += 1;
                    }
                    results.push(json!({
                        "id": id,
                        "regno": rec.regno,
                        "rm": rec.rm,
                        "nama": rec.nama,
                        "action": action,
                        "success": success,
                        "encounter_id": result.get("encounter_id").cloned().unwrap_or(Value::Null),
                        "condition_ids": result.get("condition_ids").cloned().unwrap_or(Value::Null),
                        "message": result.get("message").cloned().unwrap_or(Value::Null),
                    }));
                }
                Err(error) => {
                    failed += 1;
                    results.push(json!({
                        "id": id,
                        "regno": rec.regno,
                        "rm": rec.rm,
                        "nama": rec.nama,
                        "action": "failed",
                        "success": false,
                        "message": error.message,
                    }));
                }
            }
        }
        Ok(json!({
            "success": failed == 0,
            "dry_run": dry_run,
            "total": results.len(),
            "created": created,
            "reused": reused,
            "failed": failed,
            "results": results,
        }))
    }

    async fn create_encounter_inner(
        &self,
        record: &mut ResumeRecord,
        dry_run: bool,
    ) -> Result<Value, BridgeError> {
        let config = SatusehatConfig::load();
        if !config.configured() {
            return Err(BridgeError::new(
                400,
                "SIMRS_NOT_CONFIGURED",
                "URL, username, dan password SIMRS belum diisi di Pengaturan.",
            ));
        }
        let monitor_date = [
            record.tgl_masuk.trim(),
            record.tgl_verif.trim(),
            record.tanggal.trim(),
        ]
        .into_iter()
        .find(|value| !value.is_empty())
        .unwrap_or("");
        if let Ok(Some(row)) =
            satusehat::simrs_find_encounter(&config, &record.rm, &record.regno, monitor_date, "RANAP")
                .await
        {
            let encounter_id = row.id_encounter.trim().to_owned();
            if !encounter_id.is_empty() {
                if !dry_run {
                    record.satusehat_encounter_id = encounter_id.clone();
                    if record.satusehat_patient_id.trim().is_empty()
                        && !row.patient_ihs.trim().is_empty()
                    {
                        record.satusehat_patient_id = row.patient_ihs.trim().to_owned();
                    }
                    if record.satusehat_sync_status.trim().is_empty()
                        || record.satusehat_sync_status == "error"
                    {
                        record.satusehat_sync_status = "pending".to_owned();
                        record.satusehat_sync_message = format!(
                            "Encounter SIMRS sudah tersedia ({}). Klik Sync SATUSEHAT untuk mengirim Composition.",
                            encounter_id
                        );
                    }
                }
                let message = if dry_run {
                    format!("Dry-run: Encounter SIMRS sudah tersedia ({encounter_id}).")
                } else {
                    format!("Encounter SIMRS sudah tersedia dan dipakai ulang ({encounter_id}).")
                };
                if !dry_run {
                    record.satusehat_bridge_status = "SENT".to_owned();
                    record.satusehat_bridge_http_status = 200;
                    record.satusehat_bridge_message = message.clone();
                    record.satusehat_bridge_logged_at = audit::now_rfc3339();
                }
                return Ok(json!({
                    "success": true,
                    "action": if dry_run { "dry-run-existing" } else { "reused-simrs" },
                    "message": message,
                    "encounter_id": encounter_id,
                    "condition_ids": record.satusehat_condition_ids.clone(),
                    "conditions_created": 0,
                    "status": "existing",
                    "http_status": 200,
                    "bridge_status": record.satusehat_bridge_status.clone(),
                    "patient_id": record.satusehat_patient_id.clone(),
                    "practitioner_id": record.satusehat_practitioner_id.clone(),
                    "record": record_value(record),
                }));
            }
        }
        let api = SatusehatApi::from_config(&config).ok_or_else(|| {
            BridgeError::new(
                400,
                "SATUSEHAT_NOT_CONFIGURED",
                "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi.",
            )
        })?;
        let token = api
            .token()
            .await
            .map_err(|error| BridgeError::new(502, "SATUSEHAT_TOKEN", error.message))?;

        let from_dmy = [record.tgl_masuk.trim(), record.tanggal.trim()]
            .into_iter()
            .find(|value| !value.is_empty())
            .unwrap_or("")
            .to_owned();
        let to_dmy = [
            record.tgl_keluar.trim(),
            record.tgl_verif.trim(),
            record.tanggal.trim(),
            from_dmy.as_str(),
        ]
        .into_iter()
        .find(|value| !value.is_empty())
        .unwrap_or("")
        .to_owned();

        let source = satusehat::simrs_encounter_source(
            &config,
            &record.rm,
            &record.regno,
            &from_dmy,
            &to_dmy,
        )
        .await?;

        let mut patient_ihs = record.satusehat_patient_id.trim().to_owned();
        if patient_ihs.is_empty() {
            let input = patient_resolve_input(record, &source);
            match patient_resolver::resolve_patient_ihs(&token, &input).await {
                Ok(id) => {
                    patient_ihs = id.clone();
                    record.satusehat_patient_id = id;
                }
                Err(error) => {
                    return Ok(patient_lookup_failure_result(record, &error, dry_run, &input.nik));
                }
            }
        }

        let practitioner_id = if record.satusehat_practitioner_id.trim().is_empty() {
            let doctor = record.dpjp.trim();
            if doctor.is_empty() {
                return Err(BridgeError::validation(
                    "Nama Dokter (DPJP) E-Resume kosong — Practitioner IHS ID tidak bisa dicocokkan.",
                ));
            }
            match find_practitioner(&config, &token, config.org_id.trim(), doctor)
                .await
                .map_err(|error| {
                    BridgeError::new(
                        502,
                        "PRACTITIONER_LOOKUP_ERROR",
                        format!("Gagal mencari Practitioner \"{doctor}\": {}", error.message),
                    )
                })?
            {
                Some((id, _display)) => {
                    record.satusehat_practitioner_id = id.clone();
                    id
                }
                None => {
                    return Err(BridgeError::validation(format!(
                        "Practitioner IHS ID dokter \"{doctor}\" tidak ditemukan di SATUSEHAT."
                    )));
                }
            }
        } else {
            record.satusehat_practitioner_id.trim().to_owned()
        };

        let plan = encounter::plan_for_source(
            &record.tempat_tidur,
            &record.eselon,
            &source.registrations,
        );
        let registration_date = source
            .registrations
            .iter()
            .map(|row| row.tanggal_reg.trim())
            .find(|value| !value.is_empty())
            .unwrap_or("");
        let start = [
            record.tgl_masuk.trim(),
            record.tgl_verif.trim(),
            registration_date,
            record.tanggal.trim(),
        ]
        .into_iter()
        .find(|value| !value.is_empty())
        .ok_or_else(|| {
            BridgeError::validation(
                "Tanggal masuk/registrasi E-Resume kosong — Encounter tidak bisa dibuat.",
            )
        })?
        .to_owned();
        let end = [
            record.tgl_keluar.trim(),
            record.tgl_verif.trim(),
            record.tanggal.trim(),
            start.as_str(),
        ]
        .into_iter()
        .find(|value| !value.is_empty())
        .unwrap_or(start.as_str())
        .to_owned();
        let diagnoses = record.icd_code_pairs();
        if diagnoses.is_empty() {
            return Err(BridgeError::validation(
                "Diagnosa (ICD-10) E-Resume kosong — Encounter finished wajib memiliki diagnosis.",
            ));
        }

        let params = encounter::EncounterParams {
            org_id: config.org_id.trim().to_owned(),
            regno: record.regno.trim().to_owned(),
            patient_ihs: patient_ihs.clone(),
            patient_name: record.nama.trim().to_owned(),
            practitioner_id: practitioner_id.clone(),
            practitioner_name: record.dpjp.trim().to_owned(),
            class_code: plan.class_code.clone(),
            class_display: plan.class_display.clone(),
            location_id: plan.location_id.clone(),
            location_display: plan.location_display.clone(),
            start,
            end,
            diagnoses,
        };
        let outcome = encounter::ensure_encounter(&token, &params, dry_run).await?;

        if !dry_run {
            if !outcome.encounter_id.trim().is_empty() {
                record.satusehat_encounter_id = outcome.encounter_id.clone();
            }
            if !outcome.condition_ids.is_empty() {
                record.satusehat_condition_ids = outcome.condition_ids.clone();
            }
            if record.satusehat_sync_status.trim().is_empty()
                || record.satusehat_sync_status == "error"
            {
                record.satusehat_sync_status = "pending".to_owned();
                record.satusehat_sync_message = format!(
                    "Encounter SATUSEHAT siap ({}). Klik Sync SATUSEHAT untuk mengirim Composition.",
                    outcome.encounter_id.trim()
                );
            }
        }

        let message = match outcome.action.as_str() {
            "created" => format!(
                "Encounter berhasil dibuat di SATUSEHAT ({}), {} Condition diagnosa.",
                outcome.encounter_id, outcome.condition_ids.len()
            ),
            "reused" => format!(
                "Encounter SATUSEHAT sudah ada dan dipakai ulang ({}).",
                outcome.encounter_id
            ),
            "dry-run-existing" => format!(
                "Dry-run: Encounter SATUSEHAT sudah ada ({}).",
                outcome.encounter_id
            ),
            "dry-run-create" => format!(
                "Dry-run: Encounter baru akan dibuat (class {}, lokasi {}).",
                outcome.class_code, plan.unit
            ),
            _ => "Encounter SATUSEHAT siap.".to_owned(),
        };
        let http_status = if outcome.action == "created" { 201 } else { 200 };
        if !dry_run {
            record.satusehat_bridge_status = "SENT".to_owned();
            record.satusehat_bridge_http_status = http_status;
            record.satusehat_bridge_message = message.clone();
            record.satusehat_bridge_logged_at = audit::now_rfc3339();
        }

        Ok(json!({
            "success": true,
            "action": outcome.action,
            "message": message,
            "http_status": http_status,
            "bridge_status": record.satusehat_bridge_status.clone(),
            "encounter_id": outcome.encounter_id,
            "condition_ids": outcome.condition_ids,
            "conditions_created": outcome.conditions_created,
            "status": outcome.status,
            "class": outcome.class_code,
            "location_id": outcome.location_id,
            "unit": plan.unit,
            "start": outcome.start_iso,
            "end": outcome.end_iso,
            "patient_id": patient_ihs,
            "practitioner_id": practitioner_id,
            "record": record_value(record),
        }))
    }

    pub async fn send_range(
        &self,
        from_ymd: &str,
        to_ymd: &str,
        limit: usize,
        dry_run: bool,
        create_encounter: bool,
        user: &str,
    ) -> Result<Value, BridgeError> {
        let from = normalize_ymd(from_ymd);
        let to = normalize_ymd(to_ymd);
        let store = self.load();
        let mut targets: Vec<u64> = store
            .records
            .iter()
            .filter(|rec| {
                let tanggal = rec.tanggal.trim();
                (from.is_empty() || tanggal >= from.as_str())
                    && (to.is_empty() || tanggal <= to.as_str())
                    && !matches!(rec.satusehat_sync_status.as_str(), "synced" | "error")
                    && (rec.satusehat_encounter_id.trim().is_empty()
                        || encounter_date_eligible(rec).is_ok())
            })
            .map(|rec| rec.id)
            .collect();
        if limit > 0 && targets.len() > limit {
            targets.truncate(limit);
        }
        let mut created = 0usize;
        let mut encounter_failed = 0usize;
        let mut synced = 0usize;
        let mut failed = 0usize;
        let mut results = Vec::new();
        for id in targets {
            let Some(rec) = self.get(id) else {
                continue;
            };
            if dry_run {
                results.push(json!({
                    "id": id,
                    "regno": rec.regno,
                    "rm": rec.rm,
                    "nama": rec.nama,
                    "action": "dry-run-sync",
                    "ttd": rec.ttd,
                    "encounter_id": rec.satusehat_encounter_id,
                }));
                continue;
            }
            let mut encounter_ok = !rec.satusehat_encounter_id.trim().is_empty();
            if !encounter_ok && create_encounter {
                match self.create_encounter(id, user, false).await {
                    Ok(result) => {
                        let success = result
                            .get("success")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        if success {
                            created += 1;
                            encounter_ok = true;
                        } else {
                            encounter_failed += 1;
                            failed += 1;
                            results.push(json!({
                                "id": id,
                                "regno": rec.regno,
                                "rm": rec.rm,
                                "nama": rec.nama,
                                "action": "encounter-failed",
                                "message": result.get("message").cloned().unwrap_or(Value::Null),
                            }));
                            continue;
                        }
                    }
                    Err(error) => {
                        encounter_failed += 1;
                        failed += 1;
                        results.push(json!({
                            "id": id,
                            "regno": rec.regno,
                            "rm": rec.rm,
                            "nama": rec.nama,
                            "action": "encounter-failed",
                            "message": error.message,
                        }));
                        continue;
                    }
                }
            }
            if !encounter_ok {
                failed += 1;
                results.push(json!({
                    "id": id,
                    "regno": rec.regno,
                    "rm": rec.rm,
                    "nama": rec.nama,
                    "action": "skipped-no-encounter",
                    "message": "Encounter SATUSEHAT belum tersedia.",
                }));
                continue;
            }
            match self.sync(id, user).await {
                Ok(result) => {
                    let success = result
                        .get("success")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if success {
                        synced += 1;
                    } else {
                        failed += 1;
                    }
                    results.push(json!({
                        "id": id,
                        "regno": rec.regno,
                        "rm": rec.rm,
                        "nama": rec.nama,
                        "action": if success { "synced" } else { "failed" },
                        "composition_id": result.get("composition_id").cloned().unwrap_or(Value::Null),
                        "message": result.get("message").cloned().unwrap_or(Value::Null),
                    }));
                }
                Err(error) => {
                    failed += 1;
                    results.push(json!({
                        "id": id,
                        "regno": rec.regno,
                        "rm": rec.rm,
                        "nama": rec.nama,
                        "action": "failed",
                        "message": error.message,
                    }));
                }
            }
        }
        Ok(json!({
            "from": from,
            "to": to,
            "dry_run": dry_run,
            "total": results.len(),
            "encounter_created": created,
            "encounter_failed": encounter_failed,
            "synced": synced,
            "failed": failed,
            "results": results,
        }))
    }

    pub async fn sync_batch(
        &self,
        ids: &[u64],
        limit: usize,
        user: &str,
    ) -> Result<Value, BridgeError> {
        let store = self.load();
        let selected: Vec<u64> = if !ids.is_empty() {
            ids.to_vec()
        } else {
            store
                .records
                .iter()
                .filter(|rec| {
                    rec.satusehat_sync_status != "synced"
                        || rec.satusehat_composition_id.trim().is_empty()
                        || rec.satusehat_synced_at.as_str() < rec.updated_at.as_str()
                })
                .map(|rec| rec.id)
                .collect()
        };
        let mut targets = selected;
        if limit > 0 && targets.len() > limit {
            targets.truncate(limit);
        }
        let mut synced = 0usize;
        let mut failed = 0usize;
        let mut results = Vec::new();
        for id in targets {
            let Some(rec) = self.get(id) else {
                continue;
            };
            match self.sync(id, user).await {
                Ok(result) => {
                    let success = result
                        .get("success")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if success {
                        synced += 1;
                    } else {
                        failed += 1;
                    }
                    results.push(json!({
                        "id": id,
                        "resume_id": rec.resume_id,
                        "rm": rec.rm,
                        "regno": rec.regno,
                        "nama": rec.nama,
                        "action": if success { "synced" } else { "failed" },
                        "composition_id": result.get("composition_id").cloned().unwrap_or(Value::Null),
                        "message": result.get("message").cloned().unwrap_or(Value::Null),
                    }));
                }
                Err(error) => {
                    failed += 1;
                    results.push(json!({
                        "id": id,
                        "resume_id": rec.resume_id,
                        "rm": rec.rm,
                        "regno": rec.regno,
                        "nama": rec.nama,
                        "action": "failed",
                        "message": error.message,
                    }));
                }
            }
        }
        Ok(json!({
            "success": failed == 0,
            "total": results.len(),
            "synced": synced,
            "failed": failed,
            "results": results,
        }))
    }

    /// Tarik E-Resume periode tertentu lalu sinkronkan yang belum terkirim/berubah.
    pub async fn auto_sync(
        &self,
        days: u32,
        dry_run: bool,
        limit: usize,
    ) -> Result<Value, BridgeError> {
        let (from_dmy, to_dmy) = satusehat::date_window(days.max(1));
        let from_ymd = normalize_ymd(&from_dmy);
        let to_ymd = normalize_ymd(&to_dmy);
        let fetch = if dry_run {
            Value::Null
        } else {
            self.fetch_from_simrs(&from_ymd, &to_ymd, false, "cron")
                .await?
        };
        let store = self.load();
        let targets = auto_sync_target_ids(&store.records, &from_ymd, &to_ymd, limit);
        let mut results = Vec::new();
        let mut synced = 0usize;
        let mut failed = 0usize;
        for id in targets {
            let Some(rec) = self.get(id) else {
                continue;
            };
            if dry_run {
                results.push(json!({
                    "id": id,
                    "rm": rec.rm,
                    "regno": rec.regno,
                    "nama": rec.nama,
                    "action": "dry-run-sync",
                }));
                continue;
            }
            match self.sync(id, "cron").await {
                Ok(result) => {
                    let success = result
                        .get("success")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if success {
                        synced += 1;
                    } else {
                        failed += 1;
                    }
                    results.push(json!({
                        "id": id,
                        "rm": rec.rm,
                        "regno": rec.regno,
                        "nama": rec.nama,
                        "action": if success { "synced" } else { "failed" },
                        "composition_id": result.get("composition_id").cloned().unwrap_or(Value::Null),
                        "message": result.get("message").cloned().unwrap_or(Value::Null),
                    }));
                }
                Err(error) => {
                    failed += 1;
                    results.push(json!({
                        "id": id,
                        "rm": rec.rm,
                        "regno": rec.regno,
                        "nama": rec.nama,
                        "action": "failed",
                        "message": error.message,
                    }));
                }
            }
        }
        Ok(json!({
            "from": from_dmy,
            "to": to_dmy,
            "dry_run": dry_run,
            "fetch": fetch,
            "synced": synced,
            "failed": failed,
            "results": results,
        }))
    }

    /// Reset error lama (Patient IHS / ICD-10) lalu coba ulang Encounter + Composition dengan resolver baru.
    pub async fn retry_patient_icd_errors(
        &self,
        limit: usize,
        dry_run: bool,
        user: &str,
    ) -> Result<Value, BridgeError> {
        let store = self.load();
        let mut ranked: Vec<(u8, u64)> = store
            .records
            .iter()
            .filter(|rec| {
                rec.satusehat_sync_status == "error"
                    && retryable_patient_icd_error(&rec.satusehat_sync_message)
            })
            .map(|rec| {
                let lower = rec.satusehat_sync_message.to_lowercase();
                let priority = if lower.contains("code not found") || lower.contains("duplicate") {
                    0
                } else {
                    1
                };
                (priority, rec.id)
            })
            .collect();
        ranked.sort_by_key(|(priority, id)| (*priority, *id));
        let mut ids: Vec<u64> = ranked.into_iter().map(|(_, id)| id).collect();
        if limit > 0 && ids.len() > limit {
            ids.truncate(limit);
        }
        if dry_run {
            return Ok(json!({
                "success": true,
                "dry_run": true,
                "total": ids.len(),
                "ids": ids,
            }));
        }
        {
            let mut store = self.load();
            for id in &ids {
                if let Some(rec) = store.records.iter_mut().find(|rec| rec.id == *id) {
                    rec.satusehat_sync_status = "pending".to_owned();
                    rec.satusehat_sync_message.clear();
                    rec.updated_at = audit::now_rfc3339();
                    rec.updated_by = user.to_owned();
                }
            }
            self.save(&store)?;
        }
        let mut results = Vec::new();
        let mut encounter_created = 0usize;
        let mut synced = 0usize;
        let mut failed = 0usize;
        for id in ids {
            let Some(record) = self.get(id) else {
                continue;
            };
            if record.satusehat_encounter_id.trim().is_empty() {
                match self.create_encounter(id, user, false).await {
                    Ok(value) => {
                        let ok = value
                            .get("success")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        if !ok {
                            failed += 1;
                            results.push(json!({
                                "id": id,
                                "regno": record.regno,
                                "rm": record.rm,
                                "action": "encounter-failed",
                                "message": value.get("message").cloned().unwrap_or(Value::Null),
                            }));
                            continue;
                        }
                        encounter_created += 1;
                    }
                    Err(error) => {
                        failed += 1;
                        results.push(json!({
                            "id": id,
                            "regno": record.regno,
                            "rm": record.rm,
                            "action": "encounter-error",
                            "message": error.message,
                        }));
                        continue;
                    }
                }
            }
            let updated = self.get(id).unwrap_or(record);
            if updated.satusehat_encounter_id.trim().is_empty() {
                failed += 1;
                results.push(json!({
                    "id": id,
                    "regno": updated.regno,
                    "rm": updated.rm,
                    "action": "no-encounter",
                    "message": "Encounter belum tersedia",
                }));
                continue;
            }
            match self.sync(id, user).await {
                Ok(value) => {
                    let ok = value
                        .get("success")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if ok {
                        synced += 1;
                    } else {
                        failed += 1;
                    }
                    results.push(json!({
                        "id": id,
                        "regno": updated.regno,
                        "rm": updated.rm,
                        "action": if ok { "synced" } else { "failed" },
                        "message": value.get("message").cloned().unwrap_or(Value::Null),
                    }));
                }
                Err(error) => {
                    failed += 1;
                    results.push(json!({
                        "id": id,
                        "regno": updated.regno,
                        "rm": updated.rm,
                        "action": "error",
                        "message": error.message,
                    }));
                }
            }
        }
        Ok(json!({
            "success": failed == 0,
            "total": results.len(),
            "encounter_created": encounter_created,
            "synced": synced,
            "failed": failed,
            "results": results,
        }))
    }
}

struct SimrsResumeRow {
    resume_id: String,
    regno: String,
    rm: String,
    nama: String,
    dpjp: String,
    tempat_tidur: String,
    eselon: String,
    tgl_masuk: String,
    tgl_keluar: String,
    tanggal: String,
    tanggal_sort: String,
    verif: bool,
    ttd: String,
    tgl_verif: String,
    diagnosa: String,
}

fn parse_resume_row(row: &Value) -> Option<SimrsResumeRow> {
    let cells = row.as_array()?;
    let cell = |index: usize| -> String {
        cells
            .get(index)
            .map(value_text)
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let resume_id = cell(8);
    if resume_id.is_empty() || resume_id.eq_ignore_ascii_case("null") {
        return None;
    }
    let regno = cell(1);
    let rm = cell(2);
    if regno.is_empty() && rm.is_empty() {
        return None;
    }
    let tanggal_sort = cell(9);
    let tgl_masuk = cell(6);
    let tgl_keluar = cell(7);
    let tanggal = tanggal_from(&tanggal_sort)
        .or_else(|| tanggal_from(&tgl_keluar))
        .or_else(|| tanggal_from(&tgl_masuk))
        .unwrap_or_default();
    let mut tgl_verif = cell(16);
    if tgl_verif == "-" || tgl_verif.eq_ignore_ascii_case("null") {
        tgl_verif.clear();
    }
    let verif = cell(10) == "1";
    let mut ttd = cell(15);
    if ttd.is_empty() || ttd.eq_ignore_ascii_case("null") {
        ttd = if verif { "Sudah" } else { "Belum" }.to_owned();
    }
    Some(SimrsResumeRow {
        resume_id,
        regno,
        rm,
        nama: cell(3),
        dpjp: cell(4),
        tempat_tidur: cell(5),
        eselon: cell(11),
        tgl_masuk,
        tgl_keluar,
        tanggal,
        tanggal_sort,
        verif,
        ttd,
        tgl_verif,
        diagnosa: cell(17),
    })
}

fn apply_row(record: &mut ResumeRecord, row: &SimrsResumeRow) -> bool {
    let mut changed = false;
    let mut set = |field: &mut String, value: &str| {
        if field != value {
            *field = value.to_owned();
            changed = true;
        }
    };
    set(&mut record.resume_id, &row.resume_id);
    set(&mut record.regno, &row.regno);
    set(&mut record.rm, &row.rm);
    set(&mut record.nama, &row.nama);
    set(&mut record.dpjp, &row.dpjp);
    set(&mut record.tempat_tidur, &row.tempat_tidur);
    set(&mut record.eselon, &row.eselon);
    set(&mut record.tgl_masuk, &row.tgl_masuk);
    set(&mut record.tgl_keluar, &row.tgl_keluar);
    set(&mut record.tanggal, &row.tanggal);
    set(&mut record.tanggal_sort, &row.tanggal_sort);
    set(&mut record.ttd, &row.ttd);
    set(&mut record.tgl_verif, &row.tgl_verif);
    set(&mut record.diagnosa, &row.diagnosa);
    if record.verif != row.verif {
        record.verif = row.verif;
        changed = true;
    }
    changed
}

pub fn record_value(rec: &ResumeRecord) -> Value {
    let mut value = serde_json::to_value(rec).unwrap_or_else(|_| json!({}));
    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            "status_composition".to_owned(),
            Value::String(if rec.is_final() {
                "final".to_owned()
            } else {
                "preliminary".to_owned()
            }),
        );
        obj.insert(
            "satusehat_sync_status_label".to_owned(),
            Value::String(sync_label(&rec.satusehat_sync_status)),
        );
        obj.insert(
            "has_detail".to_owned(),
            Value::Bool(rec.detail.has_content()),
        );
    }
    value
}

fn sync_label(value: &str) -> String {
    match value.trim().to_lowercase().as_str() {
        "synced" => "Terkirim".to_owned(),
        "error" => "Gagal".to_owned(),
        "syncing" => "Menyinkronkan…".to_owned(),
        _ => "Belum Sinkron".to_owned(),
    }
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    }
}

fn parse_resume_detail(html: &str) -> ResumeDetail {
    let mut detail = ResumeDetail {
        riwayat_penyakit: extract_js_value(html, "riwayat_penyakit_rnp"),
        komorbid: extract_js_value(html, "komorbid_rnp"),
        indikasi: extract_js_value(html, "indikasi_pasien_rnp"),
        pemeriksaan_fisik: extract_js_value(html, "pemeriksaan_fisik_rnp"),
        pemeriksaan_penunjang: extract_js_value(html, "pemeriksaan_penunjang_rnp"),
        diagnosa_utama: extract_js_value(html, "diagnosa_utama_rnp"),
        icd10_utama: extract_select2_id(html, "icd10_du"),
        alergi: extract_js_value(html, "alergireaksi_obat_rnp"),
        diet: extract_js_value(html, "dietpasien_rnp"),
        instruksi: extract_js_value(html, "instruksianjuran_rnp"),
        segera_kembali: extract_js_value(html, "segerakembali_rnp"),
        kondisi_keluar: extract_js_value(html, "kondisikeluar_rnp"),
        tensi: extract_js_value(html, "tensi_rnp"),
        nadi: extract_js_value(html, "nadi_rnp"),
        bb: extract_js_value(html, "bb_rnp"),
        suhu: extract_js_value(html, "suhu_rnp"),
        nafas: extract_js_value(html, "nafas_rnp"),
        tgl_kontrol: extract_js_value(html, "tgl_kontrolpoli"),
        jam_kontrol: extract_js_value(html, "jam_kontrolpoli"),
        ..ResumeDetail::default()
    };
    for index in 1..=10 {
        let nama = extract_js_value(html, &format!("diagnosa_sekunder_rnp{index}"));
        let icd10 = extract_select2_id(html, &format!("icd10_ds{index}"));
        if !nama.is_empty() || !icd10.is_empty() {
            detail
                .diagnosa_sekunder
                .push(json!({"nama": nama, "icd10": icd10}));
        }
    }
    for index in 1..=7 {
        let nama = extract_js_value(html, &format!("tindakanprosedur_rnp{index}"));
        let icd9 = extract_select2_id(html, &format!("icd9_tp{index}"));
        if !nama.is_empty() || !icd9.is_empty() {
            detail
                .tindakan
                .push(json!({"nama": nama, "icd9": icd9}));
        }
    }
    if let Some(index) = checked_radio_index(html, "alasanpulang_rnp") {
        detail.alasan_pulang = match index {
            1 => "Sembuh".to_owned(),
            2 => "Pindah Rumah Sakit".to_owned(),
            3 => "Pulang atas permintaan sendiri".to_owned(),
            4 => "Meninggal".to_owned(),
            _ => {
                let lain = extract_js_value(html, "alasanpulanglainya_rnp");
                if lain.is_empty() {
                    "Lain - Lain".to_owned()
                } else {
                    format!("Lain - Lain: {lain}")
                }
            }
        };
    }
    if let Some(index) = checked_radio_index(html, "dilanjutkan_rnp") {
        detail.tindak_lanjut = match index {
            1 => "Poliklinik".to_owned(),
            2 => "Rumah Sakit Lain".to_owned(),
            3 => "Puskesmas".to_owned(),
            4 => "Dokter luar".to_owned(),
            _ => extract_js_value(html, "dilanjutkanlainya_rnp"),
        };
    }
    detail
}

fn extract_js_value(html: &str, id: &str) -> String {
    let patterns = [
        format!("$('#{id}').val("),
        format!("$(\"#{id}\").val("),
    ];
    for pattern in patterns {
        let Some(pos) = html.find(&pattern) else {
            continue;
        };
        let rest = html[pos + pattern.len()..].trim_start();
        if let Some(value) = parse_js_literal(rest) {
            return value;
        }
    }
    String::new()
}

fn extract_select2_id(html: &str, id: &str) -> String {
    let patterns = [
        format!("#{id}').select2('data'"),
        format!("#{id}\").select2('data'"),
        format!("#{id}').select2(\"data\""),
        format!("#{id}\").select2(\"data\""),
    ];
    for pattern in patterns {
        let Some(pos) = html.find(&pattern) else {
            continue;
        };
        let segment = &html[pos..];
        let window = &segment[..segment.len().min(400)];
        let Some(id_pos) = window.find("id:") else {
            continue;
        };
        let rest = window[id_pos + 3..].trim_start();
        if let Some(value) = parse_js_literal(rest) {
            let value = value.trim().to_uppercase();
            if !value.is_empty() {
                return value;
            }
        }
    }
    String::new()
}

fn parse_js_literal(text: &str) -> Option<String> {
    let mut chars = text.chars();
    let quote = chars.next()?;
    if !matches!(quote, '\'' | '"' | '`') {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    while let Some(ch) = chars.next() {
        if escaped {
            escaped = false;
            match ch {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '\\' => out.push('\\'),
                '\'' => out.push('\''),
                '"' => out.push('"'),
                '`' => out.push('`'),
                '0' => out.push('\0'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if let Ok(code) = u32::from_str_radix(&hex, 16) {
                        if let Some(decoded) = char::from_u32(code) {
                            out.push(decoded);
                        }
                    }
                }
                other => out.push(other),
            }
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == quote {
            break;
        }
        out.push(ch);
    }
    Some(out)
}

fn checked_radio_index(html: &str, name: &str) -> Option<usize> {
    for index in 1..=5 {
        let patterns = [
            format!("#{name}{index}').prop('checked', true)"),
            format!("#{name}{index}\").prop('checked', true)"),
        ];
        if patterns.iter().any(|pattern| html.contains(pattern)) {
            return Some(index);
        }
    }
    None
}

fn encounter_date_eligible(record: &ResumeRecord) -> Result<(), String> {
    let raw = if !record.tanggal.trim().is_empty() {
        record.tanggal.trim()
    } else {
        record.tgl_keluar.trim()
    };
    let tanggal = normalize_ymd(raw);
    if tanggal.len() != 10 {
        return Err(format!(
            "Encounter ditunda: tanggal keluar E-Resume ({}) tidak valid.",
            if raw.is_empty() { "-" } else { raw }
        ));
    }
    let (from_dmy, _) = satusehat::date_window(5);
    let min_date = normalize_ymd(&from_dmy);
    if tanggal.as_str() > min_date.as_str() {
        return Err(format!(
            "Encounter ditunda: tanggal keluar {} belum lebih dari 3 hari. Prioritaskan pembuatan Encounter dari SIMRS.",
            if record.tgl_keluar.trim().is_empty() {
                raw
            } else {
                record.tgl_keluar.trim()
            }
        ));
    }
    Ok(())
}

fn first_text(primary: &str, fallback: &str) -> String {
    if !primary.trim().is_empty() {
        primary.trim().to_owned()
    } else {
        fallback.trim().to_owned()
    }
}

fn strip_baby_suffix(name: &str) -> String {
    let upper = name.to_uppercase();
    for marker in [", BY.", ", BY "] {
        if let Some(index) = upper.find(marker) {
            return name[..index].trim().to_owned();
        }
    }
    name.trim().to_owned()
}

fn patient_resolve_input(
    record: &ResumeRecord,
    source: &satusehat::SimrsEncounterSource,
) -> PatientResolveInput {
    patient_resolve_input_from_source(&record.rm, &record.nama, source)
}

pub(crate) fn patient_resolve_input_from_source(
    no_rkm_medis: &str,
    nama_record: &str,
    source: &satusehat::SimrsEncounterSource,
) -> PatientResolveInput {
    let patient = &source.patient;
    let mother = source.mother.as_ref();
    let newborn = source.is_newborn || patient.is_newborn || mother.is_some();
    let mother_field = |field: fn(&satusehat::SimrsPatientInfo) -> &str| -> String {
        mother
            .map(|info| field(info).trim().to_owned())
            .unwrap_or_default()
    };
    let nama_ibu = mother_field(|info| &info.nama);
    let nama_ibu = if nama_ibu.is_empty() {
        patient.nama_ibu.trim().to_owned()
    } else {
        nama_ibu
    };
    let nik = if newborn {
        String::new()
    } else if !patient.nik.trim().is_empty() {
        patient.nik.trim().to_owned()
    } else {
        source.nik.trim().to_owned()
    };
    let nik_ibu = mother_field(|info| &info.nik);
    let nama = if newborn {
        if !nama_record.trim().is_empty() {
            nama_record.trim().to_owned()
        } else {
            strip_baby_suffix(&patient.nama)
        }
    } else if !patient.nama.trim().is_empty() {
        strip_baby_suffix(&patient.nama)
    } else {
        nama_record.trim().to_owned()
    };
    PatientResolveInput {
        no_rkm_medis: no_rkm_medis.trim().to_owned(),
        nama,
        nik,
        tgl_lahir: patient.tgl_lahir.trim().to_owned(),
        jenis_kelamin: patient.jenis_kelamin.trim().to_owned(),
        is_newborn: newborn,
        nik_ibu,
        nama_ibu,
        tgl_lahir_ibu: mother_field(|info| &info.tgl_lahir),
        jenis_kelamin_ibu: mother_field(|info| &info.jenis_kelamin),
        telepon: patient.telepon.trim().to_owned(),
        telepon_ibu: mother_field(|info| &info.telepon),
        alamat: first_text(&patient.alamat, &mother_field(|info| &info.alamat)),
        kota: first_text(
            &patient.kabupaten_nama,
            &mother_field(|info| &info.kabupaten_nama),
        ),
        kodepos: first_text(&patient.kodepos, &mother_field(|info| &info.kodepos)),
        tempat_lahir: patient.tempat_lahir.trim().to_owned(),
        provinsi: first_text(&patient.provinsi, &mother_field(|info| &info.provinsi)),
        kabupaten: first_text(&patient.kabupaten, &mother_field(|info| &info.kabupaten)),
        kecamatan: first_text(&patient.kecamatan, &mother_field(|info| &info.kecamatan)),
        kelurahan: first_text(&patient.kelurahan, &mother_field(|info| &info.kelurahan)),
        rt: first_text(&patient.rt, &mother_field(|info| &info.rt)),
        rw: first_text(&patient.rw, &mother_field(|info| &info.rw)),
        multiple_birth_integer: patient
            .anak_ke
            .trim()
            .parse::<i32>()
            .ok()
            .filter(|value| *value > 0),
    }
}

fn patient_lookup_failure_result(
    record: &mut ResumeRecord,
    error: &PatientLookupError,
    dry_run: bool,
    nik: &str,
) -> Value {
    let status = error.status_code();
    let message = error.to_string();
    if !dry_run {
        let _ = NikNotFoundService::new().record(
            &record.nama,
            &record.rm,
            nik,
            &status,
            &message,
            false,
            &record.eselon,
        );
        record.satusehat_bridge_status = status.to_owned();
        record.satusehat_bridge_http_status = 0;
        record.satusehat_bridge_message = message.clone();
        record.satusehat_bridge_logged_at = audit::now_rfc3339();
        if error.is_permanent() {
            record.satusehat_sync_status = "error".to_owned();
            record.satusehat_sync_message = format!("Patient IHS gagal ({status}): {message}");
        } else if record.satusehat_sync_status.trim().is_empty()
            || record.satusehat_sync_status == "error"
        {
            record.satusehat_sync_status = "pending".to_owned();
            record.satusehat_sync_message = format!("Patient IHS sementara gagal ({status}): {message}");
        }
    }
    json!({
        "success": false,
        "action": "patient-lookup-failed",
        "status": status,
        "bridge_status": status,
        "http_status": 0,
        "message": message,
        "retryable": !error.is_permanent(),
        "record": record_value(record),
    })
}

pub fn normalize_ymd(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 10 && value.as_bytes().get(4) == Some(&b'-') {
        return value[0..10].to_owned();
    }
    if let Some(ymd) = tanggal_from(value) {
        return ymd;
    }
    String::new()
}

fn tanggal_from(value: &str) -> Option<String> {
    let value = value.trim();
    if value.len() >= 10 && value.as_bytes().get(4) == Some(&b'-') {
        let y = &value[0..4];
        let m = &value[5..7];
        let d = &value[8..10];
        if y.chars().all(|c| c.is_ascii_digit())
            && m.chars().all(|c| c.is_ascii_digit())
            && d.chars().all(|c| c.is_ascii_digit())
        {
            return Some(format!("{y}-{m}-{d}"));
        }
    }
    let mut parts = value.split('/');
    let day = parts.next()?.trim().parse::<u32>().ok()?;
    let month = parts.next()?.trim().parse::<u32>().ok()?;
    let year = parts.next()?.trim().parse::<i32>().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(format!("{year:04}-{month:02}-{day:02}"))
}

fn ymd_to_dmy(ymd: &str) -> String {
    if ymd.len() >= 10 && ymd.as_bytes().get(4) == Some(&b'-') {
        return format!("{}/{}/{}", &ymd[8..10], &ymd[5..7], &ymd[0..4]);
    }
    ymd.to_owned()
}

fn normalize_code(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect::<String>()
        .to_uppercase()
}

struct SyncHit {
    id: String,
    action: String,
    http_status: u16,
    message: String,
    extra_status: String,
    extra_message: String,
    extra_summary: Value,
}

async fn sync_record(
    config: &SatusehatConfig,
    record: &mut ResumeRecord,
) -> Result<SyncHit, (u16, String)> {
    if config.org_id.trim().is_empty() {
        return Err((
            0,
            "Organization ID SATUSEHAT belum dikonfigurasi (Pengaturan → SatuSehat)."
                .to_owned(),
        ));
    }
    if config.client_id.trim().is_empty() || config.client_secret.trim().is_empty() {
        return Err((
            0,
            "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi.".to_owned(),
        ));
    }
    if record.regno.trim().is_empty() && record.rm.trim().is_empty() {
        return Err((0, "Regno/No. RM E-Resume kosong.".to_owned()));
    }

    if !record.detail.has_content()
        && let Ok(html) =
            satusehat::simrs_eresume_detail_html(config, &record.resume_id).await
    {
        record.detail = parse_resume_detail(&html);
    }

    if record.satusehat_encounter_id.trim().is_empty() {
        let tanggal = if !record.tgl_masuk.trim().is_empty() {
            record.tgl_masuk.trim()
        } else {
            record.tanggal.trim()
        };
        let row = satusehat::simrs_find_encounter(
            config,
            &record.rm,
            &record.regno,
            tanggal,
            "RANAP",
        )
        .await
        .map_err(|error| (0u16, error.message))?;
        let Some(row) = row else {
            return Err((
                0,
                format!(
                    "Encounter SATUSEHAT belum tersedia untuk Regno {} (No. RM {}). Pastikan kunjungan sudah berstatus \"Terkirim\" di monitoring SATUSEHAT SIMRS.",
                    record.regno.trim(),
                    record.rm.trim()
                ),
            ));
        };
        record.satusehat_encounter_id = row.id_encounter.trim().to_owned();
        if record.satusehat_patient_id.trim().is_empty() {
            record.satusehat_patient_id = row.patient_ihs.trim().to_owned();
        }
        if record.regno.trim().is_empty() {
            record.regno = row.regno.trim().to_owned();
        }
        if record.rm.trim().is_empty() {
            record.rm = row.rm.trim().to_owned();
        }
        if record.nama.trim().is_empty() {
            record.nama = row.nama.trim().to_owned();
        }
        if record.dpjp.trim().is_empty() {
            record.dpjp = row.dpjp.trim().to_owned();
        }
    }

    let encounter_id = record.satusehat_encounter_id.trim().to_owned();
    if encounter_id.is_empty() {
        return Err((0, "Encounter SATUSEHAT belum tersedia.".to_owned()));
    }
    let ihs = record.satusehat_patient_id.trim().to_owned();
    if ihs.is_empty() {
        return Err((
            0,
            "IHS ID pasien belum tersedia/tidak ditemukan di monitoring SATUSEHAT SIMRS."
                .to_owned(),
        ));
    }

    let api = SatusehatApi::from_config(config)
        .ok_or((0u16, "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi.".to_owned()))?;
    let token = api.token().await.map_err(|error| (0u16, error.message))?;

    if record.satusehat_practitioner_id.trim().is_empty() {
        let doctor = record.dpjp.trim();
        if doctor.is_empty() {
            return Err((
                0,
                "Nama Dokter (DPJP) E-Resume kosong — Practitioner IHS ID tidak bisa dicocokkan."
                    .to_owned(),
            ));
        }
        match find_practitioner(config, &token, config.org_id.trim(), doctor)
            .await
            .map_err(|error| (0u16, error.message))?
        {
            Some((id, _display)) => {
                record.satusehat_practitioner_id = id;
            }
            None => {
                return Err((
                    0,
                    format!(
                        "Practitioner IHS ID dokter \"{doctor}\" tidak ditemukan di SATUSEHAT. Pastikan nama dokter terdaftar di Master Practitioner SATUSEHAT."
                    ),
                ));
            }
        }
    }

    let mut condition_ids: Vec<String> = record
        .satusehat_condition_ids
        .iter()
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty())
        .collect();
    if condition_ids.is_empty() {
        let codes = record.icd_codes();
        condition_ids = find_conditions(&token, &encounter_id, &ihs, &codes)
            .await
            .map_err(|error| (0u16, error.message))?;
        if condition_ids.is_empty() {
            return Err((
                0,
                format!(
                    "Condition diagnosa belum tersedia di SATUSEHAT untuk Encounter {encounter_id}. Pastikan diagnosa (ICD-10) sudah dikirim dari SIMRS."
                ),
            ));
        }
        record.satusehat_condition_ids = condition_ids.clone();
    }

    let mut previous_id = record.satusehat_composition_id.trim().to_owned();
    if previous_id.is_empty()
        && let Some(existing) = find_existing_composition(&token, &ihs, &encounter_id).await
    {
        previous_id = existing.clone();
        record.satusehat_composition_id = existing;
    }
    let action = if previous_id.is_empty() { "POST" } else { "PUT" };
    let payload = build_composition_payload(config, record, &condition_ids);
    let body_text = serde_json::to_string(&payload)
        .map_err(|error| (0u16, format!("Gagal encode payload Composition: {error}")))?;
    let url = if action == "POST" {
        format!("{SATUSEHAT_BASE}/fhir-r4/v1/Composition")
    } else {
        format!(
            "{SATUSEHAT_BASE}/fhir-r4/v1/Composition/{}",
            encode(&previous_id)
        )
    };
    let headers = vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("Accept".to_owned(), "application/json".to_owned()),
        ("Content-Type".to_owned(), "application/json".to_owned()),
    ];
    let response =
        crate::pacs::ss_http::request(action, &url, &headers, Some(&body_text), 30)
            .await
            .map_err(|error| {
                (0u16, format!("Koneksi ke API SATUSEHAT gagal: {error}"))
            })?;

    let mut status = response.status;
    let mut body = response.body;
    let mut decoded: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        let message = extract_fhir_error(&decoded, &body, status);
        if action == "POST" && message.to_ascii_lowercase().contains("duplicate") {
            if let Some(existing) = find_existing_composition(&token, &ihs, &encounter_id).await {
                record.satusehat_composition_id = existing.clone();
                previous_id = existing.clone();
                let payload = build_composition_payload(config, record, &condition_ids);
                let body_text = serde_json::to_string(&payload).map_err(|error| {
                    (0u16, format!("Gagal encode payload Composition: {error}"))
                })?;
                let url = format!(
                    "{SATUSEHAT_BASE}/fhir-r4/v1/Composition/{}",
                    encode(&existing)
                );
                let retry =
                    crate::pacs::ss_http::request("PUT", &url, &headers, Some(&body_text), 30)
                        .await
                        .map_err(|error| {
                            (0u16, format!("Koneksi ke API SATUSEHAT gagal: {error}"))
                        })?;
                status = retry.status;
                body = retry.body;
                decoded = serde_json::from_str(&body).unwrap_or(Value::Null);
                if !(200..300).contains(&status) {
                    return Err((status, extract_fhir_error(&decoded, &body, status)));
                }
            } else {
                return Err((status, message));
            }
        } else {
            return Err((status, message));
        }
    }
    let action = if previous_id.is_empty() { "POST" } else { "PUT" };
    let new_id = decoded
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| previous_id.clone());
    if new_id.is_empty() {
        return Err((status, "Respons SATUSEHAT tidak memuat ID Composition.".to_owned()));
    }
    record.satusehat_composition_status = if record.is_final() {
        "final".to_owned()
    } else {
        "preliminary".to_owned()
    };
    let (extra_status, extra_message, extra_summary) =
        sync_extra_resources(config, record, &token, &encounter_id, &ihs, &condition_ids)
            .await;
    Ok(SyncHit {
        id: new_id,
        action: action.to_owned(),
        http_status: status,
        message: if action == "POST" {
            "Composition berhasil dibuat di SATUSEHAT.".to_owned()
        } else {
            "Composition berhasil diperbarui di SATUSEHAT.".to_owned()
        },
        extra_status,
        extra_message,
        extra_summary,
    })
}

async fn find_existing_composition(
    token: &str,
    ihs: &str,
    encounter_id: &str,
) -> Option<String> {
    let encounter_ref = format!("Encounter/{}", encounter_id.trim());
    let urls = [
        format!(
            "{SATUSEHAT_BASE}/fhir-r4/v1/Composition?encounter={}&_count=20",
            encode(&encounter_ref)
        ),
        format!(
            "{SATUSEHAT_BASE}/fhir-r4/v1/Composition?subject={}&_count=100",
            encode(&format!("Patient/{}", ihs.trim()))
        ),
    ];
    for (index, url) in urls.iter().enumerate() {
        let Ok((status, value)) = ss_get(token, url).await else {
            continue;
        };
        if !(200..300).contains(&status) {
            continue;
        }
        for resource in bundle_resources(&value) {
            let Some(id) = resource
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            else {
                continue;
            };
            let encounter_match = resource
                .get("encounter")
                .and_then(|value| value.get("reference"))
                .and_then(Value::as_str)
                .map(|value| value.trim().eq_ignore_ascii_case(&encounter_ref))
                .unwrap_or(false);
            let type_match = resource
                .get("type")
                .and_then(|value| value.get("coding"))
                .and_then(Value::as_array)
                .map(|items| {
                    items.iter().any(|coding| {
                        coding
                            .get("code")
                            .and_then(Value::as_str)
                            .map(|code| code.trim() == RESUME_TYPE_CODE)
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false);
            if encounter_match || (index == 0 && type_match) || (index > 0 && encounter_match) {
                return Some(id.to_owned());
            }
        }
    }
    None
}

fn retryable_patient_icd_error(message: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains("patient ihs id tidak ditemukan")
        || lower.contains("code not found")
        || lower.contains("ihs id pasien belum tersedia")
        || lower.contains("found duplicate: composition")
}

fn satusehat_headers(token: &str, with_json: bool) -> Vec<(String, String)> {
    let mut headers = vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("Accept".to_owned(), "application/json".to_owned()),
    ];
    if with_json {
        headers.push(("Content-Type".to_owned(), "application/json".to_owned()));
    }
    headers
}

async fn ss_get(token: &str, url: &str) -> Result<(u16, Value), String> {
    let response = crate::pacs::ss_http::request(
        "GET",
        url,
        &satusehat_headers(token, false),
        None,
        30,
    )
    .await?;
    let value = serde_json::from_str::<Value>(&response.body).unwrap_or(Value::Null);
    Ok((response.status, value))
}

async fn ss_send(
    token: &str,
    method: &str,
    url: &str,
    payload: &Value,
) -> Result<(u16, Value, String), String> {
    let body = serde_json::to_string(payload)
        .map_err(|error| format!("Gagal encode payload: {error}"))?;
    let response = crate::pacs::ss_http::request(
        method,
        url,
        &satusehat_headers(token, true),
        Some(&body),
        30,
    )
    .await?;
    let value = serde_json::from_str::<Value>(&response.body).unwrap_or(Value::Null);
    Ok((response.status, value, response.body))
}

fn bundle_resources(value: &Value) -> Vec<&Value> {
    value
        .get("entry")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry.get("resource"))
                .collect()
        })
        .unwrap_or_default()
}

fn coded_values(resource: &Value, field: &str) -> Vec<String> {
    let mut values = Vec::new();
    if let Some(code) = resource.get(field) {
        if let Some(coding) = code.get("coding").and_then(Value::as_array) {
            for item in coding {
                if let Some(value) = item.get("code").and_then(Value::as_str) {
                    let value = normalize_code(value);
                    if !value.is_empty() {
                        values.push(value);
                    }
                }
            }
        }
        if let Some(text) = code.get("text").and_then(Value::as_str) {
            let value = normalize_name(text);
            if !value.is_empty() {
                values.push(value);
            }
        }
    }
    values
}

async fn upsert_single_resource(
    token: &str,
    resource: &str,
    stored_id: &str,
    duplicate_id: Option<String>,
    payload: &Value,
) -> Result<(String, String), String> {
    let stored_id = stored_id.trim();
    if !stored_id.is_empty() {
        let mut body = payload.clone();
        if let Some(object) = body.as_object_mut() {
            object.insert("id".to_owned(), Value::String(stored_id.to_owned()));
        }
        let url = format!(
            "{SATUSEHAT_BASE}/fhir-r4/v1/{resource}/{}",
            encode(stored_id)
        );
        let (status, decoded, raw) = ss_send(token, "PUT", &url, &body).await?;
        if !(200..300).contains(&status) {
            return Err(extract_fhir_error(&decoded, &raw, status));
        }
        let id = decoded
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(stored_id)
            .to_owned();
        return Ok((id, "updated".to_owned()));
    }
    if let Some(id) = duplicate_id.filter(|value| !value.trim().is_empty()) {
        return Ok((id, "exists".to_owned()));
    }
    let url = format!("{SATUSEHAT_BASE}/fhir-r4/v1/{resource}");
    let (status, decoded, raw) = ss_send(token, "POST", &url, payload).await?;
    if !(200..300).contains(&status) {
        return Err(extract_fhir_error(&decoded, &raw, status));
    }
    let id = decoded
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("Respons SATUSEHAT tidak memuat ID {resource}."))?;
    Ok((id, "created".to_owned()))
}

async fn sync_allergy_resource(
    token: &str,
    record: &mut ResumeRecord,
    ihs: &str,
    encounter_id: &str,
    practitioner_ref: &str,
    date_iso: &str,
) -> (Value, Vec<String>) {
    let alergi = record.detail.alergi.trim().to_owned();
    if alergi.is_empty()
        || alergi.eq_ignore_ascii_case("-")
        || alergi.to_lowercase().contains("tidak diketahui")
    {
        return (json!({"action": "skipped", "message": "Tidak ada data alergi"}), Vec::new());
    }
    let lower = alergi.to_lowercase();
    let no_known = lower.contains("tidak ada");
    let (code_value, verification_code, verification_display) = if no_known {
        (
            json!({
                "coding": [{
                    "system": "http://snomed.info/sct",
                    "code": "716186003",
                    "display": "No known allergy",
                }],
                "text": alergi,
            }),
            "confirmed",
            "Confirmed",
        )
    } else {
        (
            json!({"text": alergi}),
            "unconfirmed",
            "Unconfirmed",
        )
    };
    let mut duplicate = None;
    let url = format!(
        "{SATUSEHAT_BASE}/fhir-r4/v1/AllergyIntolerance?patient={}&_count=100",
        encode(&format!("Patient/{ihs}"))
    );
    if let Ok((status, value)) = ss_get(token, &url).await {
        if (200..300).contains(&status) {
            let target = normalize_name(&alergi);
            for resource in bundle_resources(&value) {
                let text = resource
                    .get("code")
                    .and_then(|code| code.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let codes = coded_values(resource, "code");
                let code_match = no_known && codes.iter().any(|code| code == "716186003");
                if normalize_name(text) == target || code_match {
                    duplicate = resource
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    break;
                }
            }
        }
    }
    let payload = json!({
        "resourceType": "AllergyIntolerance",
        "clinicalStatus": {
            "coding": [{
                "system": "http://terminology.hl7.org/CodeSystem/allergyintolerance-clinical",
                "code": "active",
                "display": "Active",
            }]
        },
        "verificationStatus": {
            "coding": [{
                "system": "http://terminology.hl7.org/CodeSystem/allergyintolerance-verification",
                "code": verification_code,
                "display": verification_display,
            }]
        },
        "type": "allergy",
        "category": ["medication"],
        "code": code_value,
        "patient": {"reference": format!("Patient/{ihs}"), "display": record.nama.trim()},
        "encounter": {"reference": format!("Encounter/{encounter_id}")},
        "recordedDate": date_iso,
        "recorder": {"reference": practitioner_ref},
        "note": [{"text": alergi}],
    });
    let stored = record
        .satusehat_allergy_ids
        .first()
        .cloned()
        .unwrap_or_default();
    match upsert_single_resource(token, "AllergyIntolerance", &stored, duplicate, &payload).await {
        Ok((id, action)) => {
            if !record.satusehat_allergy_ids.contains(&id) {
                record.satusehat_allergy_ids.push(id.clone());
            }
            (json!({"action": action, "id": id}), Vec::new())
        }
        Err(error) => (
            json!({"action": "failed"}),
            vec![format!("AllergyIntolerance: {error}")],
        ),
    }
}

async fn sync_clinical_impression(
    token: &str,
    record: &mut ResumeRecord,
    ihs: &str,
    encounter_id: &str,
    practitioner_ref: &str,
    date_iso: &str,
    condition_ids: &[String],
) -> (Value, Vec<String>) {
    let detail = &record.detail;
    let mut summary_parts = Vec::new();
    if !detail.kondisi_keluar.trim().is_empty() {
        summary_parts.push(format!(
            "Kondisi saat pulang: {}",
            detail.kondisi_keluar.trim()
        ));
    }
    if !detail.alasan_pulang.trim().is_empty() {
        summary_parts.push(format!("Alasan pulang: {}", detail.alasan_pulang.trim()));
    }
    if !detail.instruksi.trim().is_empty() {
        summary_parts.push(format!("Instruksi: {}", detail.instruksi.trim()));
    }
    if !detail.tindak_lanjut.trim().is_empty() {
        summary_parts.push(format!(
            "Pengobatan dilanjutkan: {}",
            detail.tindak_lanjut.trim()
        ));
    }
    let mut description_parts = Vec::new();
    if !detail.riwayat_penyakit.trim().is_empty() {
        description_parts.push(detail.riwayat_penyakit.trim().to_owned());
    }
    if !detail.komorbid.trim().is_empty() {
        description_parts.push(format!("Komorbid: {}", detail.komorbid.trim()));
    }
    if !detail.pemeriksaan_fisik.trim().is_empty() {
        description_parts.push(format!(
            "Pemeriksaan fisik: {}",
            detail.pemeriksaan_fisik.trim()
        ));
    }
    let summary = if summary_parts.is_empty() {
        "Resume medis rawat inap.".to_owned()
    } else {
        summary_parts.join("\n")
    };
    let description = description_parts.join("\n");
    let prognosis_text = if !detail.kondisi_keluar.trim().is_empty() {
        detail.kondisi_keluar.trim().to_owned()
    } else if !detail.alasan_pulang.trim().is_empty() {
        detail.alasan_pulang.trim().to_owned()
    } else {
        "Tidak diketahui".to_owned()
    };
    let (prognosis_code, prognosis_display) = prognosis_snomed(&prognosis_text);
    let mut duplicate = None;
    let url = format!(
        "{SATUSEHAT_BASE}/fhir-r4/v1/ClinicalImpression?encounter={}&_count=10",
        encode(&format!("Encounter/{encounter_id}"))
    );
    if let Ok((status, value)) = ss_get(token, &url).await {
        if (200..300).contains(&status) {
            duplicate = bundle_resources(&value)
                .first()
                .and_then(|resource| resource.get("id"))
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
    }
    let problems: Vec<Value> = condition_ids
        .iter()
        .map(|id| json!({"reference": format!("Condition/{id}")}))
        .collect();
    let payload = json!({
        "resourceType": "ClinicalImpression",
        "status": "completed",
        "code": {
            "coding": [{
                "system": "http://snomed.info/sct",
                "code": "20481000",
                "display": "Determination of prognosis",
            }]
        },
        "description": description,
        "subject": {"reference": format!("Patient/{ihs}"), "display": record.nama.trim()},
        "encounter": {"reference": format!("Encounter/{encounter_id}")},
        "effectiveDateTime": date_iso,
        "date": date_iso,
        "assessor": {"reference": practitioner_ref},
        "problem": problems,
        "summary": summary,
        "prognosisCodeableConcept": [{
            "coding": [{
                "system": "http://snomed.info/sct",
                "code": prognosis_code,
                "display": prognosis_display,
            }],
            "text": prognosis_text,
        }],
    });
    let stored = record.satusehat_clinical_impression_id.clone();
    match upsert_single_resource(
        token,
        "ClinicalImpression",
        &stored,
        duplicate,
        &payload,
    )
    .await
    {
        Ok((id, action)) => {
            record.satusehat_clinical_impression_id = id.clone();
            (json!({"action": action, "id": id}), Vec::new())
        }
        Err(error) => (
            json!({"action": "failed"}),
            vec![format!("ClinicalImpression: {error}")],
        ),
    }
}

async fn sync_careplan(
    token: &str,
    record: &mut ResumeRecord,
    ihs: &str,
    encounter_id: &str,
    practitioner_ref: &str,
    date_iso: &str,
) -> (Value, Vec<String>) {
    let detail = &record.detail;
    let mut parts = Vec::new();
    if !detail.instruksi.trim().is_empty() {
        parts.push(format!("Instruksi: {}", detail.instruksi.trim()));
    }
    if !detail.tindak_lanjut.trim().is_empty() {
        parts.push(format!(
            "Pengobatan dilanjutkan: {}",
            detail.tindak_lanjut.trim()
        ));
    }
    if !detail.diet.trim().is_empty() {
        parts.push(format!("Diet: {}", detail.diet.trim()));
    }
    if !detail.segera_kembali.trim().is_empty() {
        parts.push(format!("Segera kembali bila: {}", detail.segera_kembali.trim()));
    }
    let kontrol = format!(
        "{} {}",
        detail.tgl_kontrol.trim(),
        detail.jam_kontrol.trim()
    )
    .trim()
    .to_owned();
    if !kontrol.is_empty() {
        parts.push(format!("Kontrol: {kontrol}"));
    }
    if parts.is_empty() {
        return (json!({"action": "skipped", "message": "Tidak ada rencana tindak lanjut"}), Vec::new());
    }
    let description = parts.join("\n");
    let mut duplicate = None;
    let url = format!(
        "{SATUSEHAT_BASE}/fhir-r4/v1/CarePlan?encounter={}&_count=10",
        encode(&format!("Encounter/{encounter_id}"))
    );
    if let Ok((status, value)) = ss_get(token, &url).await {
        if (200..300).contains(&status) {
            duplicate = bundle_resources(&value)
                .first()
                .and_then(|resource| resource.get("id"))
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
    }
    let mut payload = json!({
        "resourceType": "CarePlan",
        "status": "active",
        "intent": "plan",
        "category": [{
            "coding": [{
                "system": "http://snomed.info/sct",
                "code": "736372004",
                "display": "Discharge care plan",
            }]
        }],
        "title": "Rencana Tindak Lanjut Rawat Inap",
        "description": description,
        "subject": {"reference": format!("Patient/{ihs}"), "display": record.nama.trim()},
        "encounter": {"reference": format!("Encounter/{encounter_id}")},
        "period": {"start": date_iso},
        "created": date_iso,
        "author": {"reference": practitioner_ref},
        "note": [{"text": description}],
    });
    if !detail.tgl_kontrol.trim().is_empty() {
        let kontrol_text = format!(
            "Kontrol: {} {}",
            detail.tgl_kontrol.trim(),
            detail.jam_kontrol.trim()
        )
        .trim()
        .to_owned();
        if let Some(object) = payload.as_object_mut() {
            object.insert(
                "activity".to_owned(),
                json!([{
                    "detail": {
                        "kind": "ServiceRequest",
                        "status": "scheduled",
                        "description": kontrol_text,
                        "scheduledString": kontrol_text,
                    }
                }]),
            );
        }
    }
    let stored = record.satusehat_careplan_id.clone();
    match upsert_single_resource(token, "CarePlan", &stored, duplicate, &payload).await {
        Ok((id, action)) => {
            record.satusehat_careplan_id = id.clone();
            (json!({"action": action, "id": id}), Vec::new())
        }
        Err(error) => (
            json!({"action": "failed"}),
            vec![format!("CarePlan: {error}")],
        ),
    }
}

async fn sync_procedures(
    token: &str,
    record: &mut ResumeRecord,
    ihs: &str,
    encounter_id: &str,
    practitioner_ref: &str,
    date_iso: &str,
) -> (Value, Vec<String>) {
    if record.detail.tindakan.is_empty() {
        return (json!({"action": "skipped", "created": 0}), Vec::new());
    }
    let mut existing_codes: HashSet<String> = HashSet::new();
    let mut existing_ids: Vec<String> = Vec::new();
    let url = format!(
        "{SATUSEHAT_BASE}/fhir-r4/v1/Procedure?encounter={}&_count=100",
        encode(&format!("Encounter/{encounter_id}"))
    );
    if let Ok((status, value)) = ss_get(token, &url).await {
        if (200..300).contains(&status) {
            for resource in bundle_resources(&value) {
                for code in coded_values(resource, "code") {
                    existing_codes.insert(code);
                }
                if let Some(id) = resource.get("id").and_then(Value::as_str) {
                    existing_ids.push(id.to_owned());
                }
            }
        }
    }
    let mut created = 0usize;
    let mut errors = Vec::new();
    for item in &record.detail.tindakan {
        let nama = item.get("nama").and_then(Value::as_str).unwrap_or("").trim();
        let code_raw = item.get("icd9").and_then(Value::as_str).unwrap_or("").trim();
        if nama.is_empty() && code_raw.is_empty() {
            continue;
        }
        let code_norm = normalize_code(code_raw);
        let name_norm = normalize_name(nama);
        let already = (!code_norm.is_empty() && existing_codes.contains(&code_norm))
            || (!name_norm.is_empty() && existing_codes.contains(&name_norm));
        if already {
            continue;
        }
        let code_formatted = format_icd9_code(code_raw);
        if code_formatted.is_empty() {
            // Procedure.code.coding wajib di SATUSEHAT; tindakan tanpa kode ICD-9 dilewati.
            continue;
        }
        let code = json!({
            "coding": [{
                "system": "http://hl7.org/fhir/sid/icd-9-cm",
                "code": code_formatted,
                "display": nama,
            }],
            "text": nama,
        });
        let payload = json!({
            "resourceType": "Procedure",
            "status": "completed",
            "code": code,
            "subject": {"reference": format!("Patient/{ihs}"), "display": record.nama.trim()},
            "encounter": {"reference": format!("Encounter/{encounter_id}")},
            "performedDateTime": date_iso,
            "performer": [{"actor": {"reference": practitioner_ref}}],
        });
        let endpoint = format!("{SATUSEHAT_BASE}/fhir-r4/v1/Procedure");
        match ss_send(token, "POST", &endpoint, &payload).await {
            Ok((status, decoded, raw)) => {
                if (200..300).contains(&status) {
                    if let Some(id) = decoded.get("id").and_then(Value::as_str) {
                        if !record.satusehat_procedure_ids.iter().any(|item| item == id) {
                            record.satusehat_procedure_ids.push(id.to_owned());
                        }
                    }
                    created += 1;
                } else {
                    errors.push(format!(
                        "Procedure({}): {}",
                        code_formatted,
                        extract_fhir_error(&decoded, &raw, status)
                    ));
                }
            }
            Err(error) => errors.push(format!("Procedure({code_formatted}): {error}")),
        }
    }
    (
        json!({"action": "synced", "created": created, "existing": existing_ids.len()}),
        errors,
    )
}

async fn sync_observations(
    token: &str,
    record: &mut ResumeRecord,
    ihs: &str,
    encounter_id: &str,
    practitioner_ref: &str,
    date_iso: &str,
) -> (Value, Vec<String>) {
    let detail = &record.detail;
    let mut vitals: Vec<(&str, &str, f64, &str, &str)> = Vec::new();
    if let Some((systolic, diastolic)) = parse_bp(&detail.tensi) {
        vitals.push(("8480-6", "Systolic blood pressure", systolic, "mm[Hg]", "mm[Hg]"));
        vitals.push(("8462-4", "Diastolic blood pressure", diastolic, "mm[Hg]", "mm[Hg]"));
    }
    if let Some(value) = parse_number(&detail.nadi) {
        vitals.push(("8867-4", "Heart rate", value, "beats/min", "/min"));
    }
    if let Some(value) = parse_number(&detail.nafas) {
        vitals.push(("9279-1", "Respiratory rate", value, "breaths/min", "/min"));
    }
    if let Some(value) = parse_number(&detail.suhu) {
        vitals.push(("8310-5", "Body temperature", value, "C", "Cel"));
    }
    if let Some(value) = parse_number(&detail.bb) {
        vitals.push(("29463-7", "Body weight", value, "kg", "kg"));
    }
    if vitals.is_empty() {
        return (json!({"action": "skipped", "created": 0}), Vec::new());
    }
    let mut existing_codes: HashSet<String> = HashSet::new();
    let url = format!(
        "{SATUSEHAT_BASE}/fhir-r4/v1/Observation?encounter={}&_count=200",
        encode(&format!("Encounter/{encounter_id}"))
    );
    if let Ok((status, value)) = ss_get(token, &url).await {
        if (200..300).contains(&status) {
            for resource in bundle_resources(&value) {
                for code in coded_values(resource, "code") {
                    existing_codes.insert(code);
                }
            }
        }
    }
    let mut created = 0usize;
    let mut errors = Vec::new();
    for (code, display, value, unit, unit_code) in vitals {
        if existing_codes.contains(&normalize_code(code)) {
            continue;
        }
        let payload = json!({
            "resourceType": "Observation",
            "status": "final",
            "category": [{
                "coding": [{
                    "system": "http://terminology.hl7.org/CodeSystem/observation-category",
                    "code": "vital-signs",
                    "display": "Vital Signs",
                }]
            }],
            "code": {
                "coding": [{
                    "system": LOINC_SYSTEM,
                    "code": code,
                    "display": display,
                }]
            },
            "subject": {"reference": format!("Patient/{ihs}"), "display": record.nama.trim()},
            "encounter": {"reference": format!("Encounter/{encounter_id}")},
            "effectiveDateTime": date_iso,
            "issued": date_iso,
            "performer": [{"reference": practitioner_ref}],
            "valueQuantity": {
                "value": value,
                "unit": unit,
                "system": "http://unitsofmeasure.org",
                "code": unit_code,
            },
        });
        let endpoint = format!("{SATUSEHAT_BASE}/fhir-r4/v1/Observation");
        match ss_send(token, "POST", &endpoint, &payload).await {
            Ok((status, decoded, raw)) => {
                if (200..300).contains(&status) {
                    if let Some(id) = decoded.get("id").and_then(Value::as_str) {
                        if !record.satusehat_observation_ids.iter().any(|item| item == id) {
                            record.satusehat_observation_ids.push(id.to_owned());
                        }
                    }
                    created += 1;
                } else {
                    errors.push(format!(
                        "Observation({code}): {}",
                        extract_fhir_error(&decoded, &raw, status)
                    ));
                }
            }
            Err(error) => errors.push(format!("Observation({code}): {error}")),
        }
    }
    (
        json!({"action": "synced", "created": created, "existing": existing_codes.len()}),
        errors,
    )
}

fn is_pdf_boilerplate(line: &str) -> bool {
    let line = line.trim();
    line.is_empty()
        || line.starts_with("RSMPP/")
        || line == "Pengkajian Awal Medis"
        || line == "Rawat Inap"
        || line.starts_with("Nama Pasien")
        || line.starts_with("No. RM")
        || line.starts_with("Tanggal Lahir")
        || line.starts_with("Ruang Rawat")
        || line.starts_with("Tanggal / Jam")
        || line == "RM"
        || line == "002h"
        || line.contains("Jl. Raya Patrol")
}

fn roman_heading(line: &str) -> Option<(String, String)> {
    const PREFIXES: [(&str, &str); 20] = [
        ("XX.", "XX"),
        ("XIX.", "XIX"),
        ("XVIII.", "XVIII"),
        ("XVII.", "XVII"),
        ("XVI.", "XVI"),
        ("XV.", "XV"),
        ("XIV.", "XIV"),
        ("XIII.", "XIII"),
        ("XII.", "XII"),
        ("XI.", "XI"),
        ("X.", "X"),
        ("IX.", "IX"),
        ("VIII.", "VIII"),
        ("VII.", "VII"),
        ("VI.", "VI"),
        ("V.", "V"),
        ("IV.", "IV"),
        ("III.", "III"),
        ("II.", "II"),
        ("I.", "I"),
    ];
    for (prefix, id) in PREFIXES {
        if let Some(rest) = line.strip_prefix(prefix)
            && rest.starts_with(' ')
        {
            let title = rest.trim();
            if !title.is_empty() {
                return Some((id.to_owned(), title.to_owned()));
            }
        }
    }
    None
}

fn parse_kajian_items(text: &str) -> Vec<Value> {
    let mut items = Vec::new();
    let mut current: Option<(String, String, Vec<String>)> = None;
    let flush = |current: &mut Option<(String, String, Vec<String>)>, items: &mut Vec<Value>| {
        if let Some((id, title, lines)) = current.take() {
            let content = lines.join("\n").trim().to_owned();
            if !content.is_empty() {
                items.push(json!({
                    "linkId": id,
                    "text": title,
                    "answer": [{"valueString": content}],
                }));
            }
        }
    };
    for raw in text.lines() {
        let line = raw.trim();
        if is_pdf_boilerplate(line) {
            continue;
        }
        if let Some((id, title)) = roman_heading(line) {
            flush(&mut current, &mut items);
            current = Some((id, title, Vec::new()));
        } else if let Some((_, _, lines)) = current.as_mut() {
            lines.push(line.to_owned());
        }
    }
    flush(&mut current, &mut items);
    if items.is_empty() {
        let cleaned = text
            .lines()
            .map(str::trim)
            .filter(|line| !is_pdf_boilerplate(line))
            .collect::<Vec<_>>()
            .join("\n");
        if !cleaned.trim().is_empty() {
            items.push(json!({
                "linkId": "1",
                "text": "Kajian Awal",
                "answer": [{"valueString": cleaned.trim()}],
            }));
        }
    }
    items
}

async fn sync_questionnaire_response(
    config: &SatusehatConfig,
    token: &str,
    record: &mut ResumeRecord,
    ihs: &str,
    encounter_id: &str,
    practitioner_ref: &str,
    date_iso: &str,
) -> (Value, Vec<String>) {
    if !record.satusehat_questionnaire_response_id.trim().is_empty() {
        return (
            json!({"action": "exists", "id": record.satusehat_questionnaire_response_id}),
            Vec::new(),
        );
    }
    let from = if !record.tgl_masuk.trim().is_empty() {
        record.tgl_masuk.trim()
    } else {
        record.tanggal.trim()
    };
    let to = if !record.tgl_keluar.trim().is_empty() {
        record.tgl_keluar.trim()
    } else {
        from
    };
    let pdf = match satusehat::simrs_kajian_awal_pdf(config, &record.regno, from, to).await {
        Ok(Some(pdf)) => pdf,
        Ok(None) => {
            return (
                json!({"action": "skipped", "message": "Kajian Awal SIMRS tidak ditemukan"}),
                Vec::new(),
            );
        }
        Err(error) => {
            return (
                json!({"action": "failed"}),
                vec![format!("QuestionnaireResponse: {}", error.message)],
            );
        }
    };
    let extracted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        pdf_extract::extract_text_from_mem(&pdf)
    }));
    let text = match extracted {
        Ok(Ok(text)) => text,
        Ok(Err(error)) => {
            return (
                json!({"action": "failed"}),
                vec![format!(
                    "QuestionnaireResponse: gagal ekstrak PDF Kajian Awal: {error}"
                )],
            );
        }
        Err(_) => {
            return (
                json!({"action": "failed"}),
                vec!["QuestionnaireResponse: gagal membaca PDF Kajian Awal.".to_owned()],
            );
        }
    };
    let items = parse_kajian_items(&text);
    if items.is_empty() {
        return (
            json!({"action": "skipped", "message": "Isi PDF Kajian Awal kosong"}),
            Vec::new(),
        );
    }
    let mut duplicate = None;
    let url = format!(
        "{SATUSEHAT_BASE}/fhir-r4/v1/QuestionnaireResponse?encounter={}&_count=10",
        encode(&format!("Encounter/{encounter_id}"))
    );
    if let Ok((status, value)) = ss_get(token, &url).await {
        if (200..300).contains(&status) {
            duplicate = bundle_resources(&value)
                .first()
                .and_then(|resource| resource.get("id"))
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
    }
    let payload = json!({
        "resourceType": "QuestionnaireResponse",
        "status": "completed",
        "subject": {"reference": format!("Patient/{ihs}"), "display": record.nama.trim()},
        "encounter": {"reference": format!("Encounter/{encounter_id}")},
        "authored": date_iso,
        "author": {"reference": practitioner_ref},
        "source": {"reference": format!("Patient/{ihs}"), "display": record.nama.trim()},
        "item": items,
    });
    let stored = record.satusehat_questionnaire_response_id.clone();
    match upsert_single_resource(
        token,
        "QuestionnaireResponse",
        &stored,
        duplicate,
        &payload,
    )
    .await
    {
        Ok((id, action)) => {
            record.satusehat_questionnaire_response_id = id.clone();
            (json!({"action": action, "id": id}), Vec::new())
        }
        Err(error) => (
            json!({"action": "failed"}),
            vec![format!("QuestionnaireResponse: {error}")],
        ),
    }
}

/// Kirim resource turunan E-Resume (non-obat) setelah Composition berhasil dibuat.
async fn sync_extra_resources(
    config: &SatusehatConfig,
    record: &mut ResumeRecord,
    token: &str,
    encounter_id: &str,
    ihs: &str,
    condition_ids: &[String],
) -> (String, String, Value) {
    let date_iso = composition_date(record);
    let practitioner_ref = format!(
        "Practitioner/{}",
        record.satusehat_practitioner_id.trim()
    );
    let mut summary = Map::new();
    let mut errors = Vec::new();

    let (allergy, allergy_errors) = sync_allergy_resource(
        token,
        record,
        ihs,
        encounter_id,
        &practitioner_ref,
        &date_iso,
    )
    .await;
    summary.insert("allergy_intolerance".to_owned(), allergy);
    errors.extend(allergy_errors);

    let (impression, impression_errors) = sync_clinical_impression(
        token,
        record,
        ihs,
        encounter_id,
        &practitioner_ref,
        &date_iso,
        condition_ids,
    )
    .await;
    summary.insert("clinical_impression".to_owned(), impression);
    errors.extend(impression_errors);

    let (careplan, careplan_errors) = sync_careplan(
        token,
        record,
        ihs,
        encounter_id,
        &practitioner_ref,
        &date_iso,
    )
    .await;
    summary.insert("care_plan".to_owned(), careplan);
    errors.extend(careplan_errors);

    let (procedures, procedure_errors) = sync_procedures(
        token,
        record,
        ihs,
        encounter_id,
        &practitioner_ref,
        &date_iso,
    )
    .await;
    summary.insert("procedure".to_owned(), procedures);
    errors.extend(procedure_errors);

    let (observations, observation_errors) = sync_observations(
        token,
        record,
        ihs,
        encounter_id,
        &practitioner_ref,
        &date_iso,
    )
    .await;
    summary.insert("observation".to_owned(), observations);
    errors.extend(observation_errors);

    let (questionnaire, questionnaire_errors) = sync_questionnaire_response(
        config,
        token,
        record,
        ihs,
        encounter_id,
        &practitioner_ref,
        &date_iso,
    )
    .await;
    summary.insert("questionnaire_response".to_owned(), questionnaire);
    errors.extend(questionnaire_errors);

    let (status, message) = if errors.is_empty() {
        (
            "synced".to_owned(),
            "Resource tambahan (alergi, clinical impression, care plan, prosedur, observasi, questionnaire) diproses.".to_owned(),
        )
    } else {
        (
            "partial".to_owned(),
            format!(
                "Composition berhasil; sebagian resource tambahan gagal: {}",
                errors.join("; ")
            ),
        )
    };
    (status, message, Value::Object(summary))
}

fn format_icd9_code(raw: &str) -> String {
    let raw = raw.trim().to_uppercase();
    if raw.is_empty() || raw.contains('.') {
        return raw;
    }
    if raw.len() > 2 && raw.chars().all(|ch| ch.is_ascii_digit()) {
        format!("{}.{}", &raw[..2], &raw[2..])
    } else {
        raw
    }
}

fn prognosis_snomed(text: &str) -> (&'static str, &'static str) {
    let lower = text.to_lowercase();
    if lower.contains("meninggal") || lower.contains("buruk") || lower.contains("jelek") || lower.contains("kritis") {
        ("170969009", "Prognosis bad")
    } else if lower.contains("hati") || lower.contains("guarded") {
        ("67334001", "Guarded prognosis")
    } else if lower.contains("sedang") || lower.contains("cukup") || lower.contains("fair") {
        ("65872000", "Fair prognosis")
    } else {
        ("170968001", "Prognosis good")
    }
}

fn parse_number(value: &str) -> Option<f64> {
    let cleaned: String = value
        .chars()
        .filter(|ch| ch.is_ascii_digit() || *ch == '.' || *ch == ',')
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    cleaned
        .replace(',', ".")
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite() && *number > 0.0)
}

fn parse_bp(value: &str) -> Option<(f64, f64)> {
    let mut parts = value.split('/');
    let systolic = parse_number(parts.next()?)?;
    let diastolic = parse_number(parts.next()?)?;
    if systolic > 300.0 || diastolic > 200.0 {
        return None;
    }
    Some((systolic, diastolic))
}

fn build_composition_payload(
    config: &SatusehatConfig,
    record: &ResumeRecord,
    condition_ids: &[String],
) -> Value {
    let org_id = config.org_id.trim();
    let status = if record.is_final() { "final" } else { "preliminary" };
    let date_iso = composition_date(record);
    let title = "Resume Medis Rawat Inap";
    let detail = &record.detail;

    let mut sections: Vec<Value> = Vec::new();

    let mut anamnesis_children: Vec<Value> = Vec::new();
    let mut riwayat_html = String::new();
    riwayat_html.push_str(&block("Riwayat Penyakit", &detail.riwayat_penyakit));
    riwayat_html.push_str(&block("Komorbid", &detail.komorbid));
    riwayat_html.push_str(&block("Indikasi Masuk", &detail.indikasi));
    if !riwayat_html.trim().is_empty() {
        anamnesis_children.push(section_loinc(
            "Riwayat Penyakit Pribadi Sekarang",
            "10164-2",
            "History of present illness",
            &riwayat_html,
            Vec::new(),
        ));
    }
    if !detail.alergi.trim().is_empty() {
        anamnesis_children.push(section_loinc(
            "Riwayat Alergi",
            "48765-2",
            "Allergies and adverse reactions Document",
            &block("Alergi / Reaksi Obat", &detail.alergi),
            Vec::new(),
        ));
    }
    if !anamnesis_children.is_empty() {
        sections.push(top_section_kemkes(
            "Anamnesis",
            "TK000003",
            "Anamnesis",
            anamnesis_children,
        ));
    }

    let mut fisik_html = String::new();
    fisik_html.push_str(&block("Pemeriksaan Fisik", &detail.pemeriksaan_fisik));
    fisik_html.push_str(&block("Tanda Vital", &vital_signs(detail)));
    if !fisik_html.trim().is_empty() {
        sections.push(top_section_kemkes(
            "Pemeriksaan Fisik",
            "TK000007",
            "Pemeriksaan Fisik",
            vec![section_loinc(
                "Pemeriksaan Fisik",
                "10187-3",
                "Head to toe assessment note",
                &fisik_html,
                Vec::new(),
            )],
        ));
    }

    if !detail.pemeriksaan_penunjang.trim().is_empty() {
        let penunjang_html = block(
            "Hasil Pemeriksaan Penunjang",
            &detail.pemeriksaan_penunjang,
        );
        sections.push(top_section_kemkes(
            "Pemeriksaan Penunjang",
            "TK000009",
            "Pemeriksaan Penunjang",
            vec![section_loinc(
                "Pemeriksaan Penunjang",
                "30954-2",
                "Relevant diagnostic tests and/or laboratory data",
                &penunjang_html,
                Vec::new(),
            )],
        ));
    }

    let mut diagnosa_html = String::new();
    diagnosa_html.push_str(&block(
        "Diagnosa Utama",
        &join_code_text(&detail.diagnosa_utama, &detail.icd10_utama),
    ));
    let sekunder: String = detail
        .diagnosa_sekunder
        .iter()
        .filter_map(|item| {
            let nama = item.get("nama").and_then(Value::as_str).unwrap_or("").trim();
            let code = item.get("icd10").and_then(Value::as_str).unwrap_or("").trim();
            let text = join_code_text(nama, code);
            if text.is_empty() { None } else { Some(format!("- {text}")) }
        })
        .collect::<Vec<_>>()
        .join("\n");
    diagnosa_html.push_str(&block("Diagnosa Sekunder", &sekunder));
    if diagnosa_html.trim().is_empty() && !record.diagnosa.trim().is_empty() {
        diagnosa_html.push_str(&block("Diagnosa", &record.diagnosa));
    }
    let entries: Vec<Value> = condition_ids
        .iter()
        .map(|id| json!({"reference": format!("Condition/{id}")}))
        .collect();
    if !diagnosa_html.trim().is_empty() || !entries.is_empty() {
        sections.push(top_section_kemkes(
            "Diagnosis",
            "TK000004",
            "Diagnosis",
            vec![section_loinc(
                "Diagnosis Akhir",
                "78375-3",
                "Discharge diagnosis Narrative",
                &diagnosa_html,
                entries,
            )],
        ));
    }

    if !detail.tindakan.is_empty() {
        let lines: String = detail
            .tindakan
            .iter()
            .filter_map(|item| {
                let nama = item.get("nama").and_then(Value::as_str).unwrap_or("").trim();
                let code = item.get("icd9").and_then(Value::as_str).unwrap_or("").trim();
                let text = join_code_text(nama, code);
                if text.is_empty() { None } else { Some(format!("- {text}")) }
            })
            .collect::<Vec<_>>()
            .join("\n");
        if !lines.trim().is_empty() {
            sections.push(top_section_kemkes(
                "Tindakan/Prosedur Medis",
                "TK000005",
                "Tindakan/Prosedur Medis",
                vec![section_loinc(
                    "Tindakan / Prosedur",
                    "47519-4",
                    "History of Procedures",
                    &block("Tindakan / Prosedur", &lines),
                    Vec::new(),
                )],
            ));
        }
    }

    let kondisi_html = block("Kondisi Saat Pulang", &detail.kondisi_keluar);
    if !kondisi_html.trim().is_empty() {
        sections.push(section_loinc(
            "Kondisi Saat Meninggalkan Rumah Sakit",
            "10184-0",
            "Hospital discharge physical findings Narrative",
            &kondisi_html,
            Vec::new(),
        ));
    }

    let mut tindak_html = String::new();
    tindak_html.push_str(&block("Alasan Pulang", &detail.alasan_pulang));
    tindak_html.push_str(&block("Pengobatan Dilanjutkan", &detail.tindak_lanjut));
    let kontrol = format!(
        "{} {}",
        detail.tgl_kontrol.trim(),
        detail.jam_kontrol.trim()
    )
    .trim()
    .to_owned();
    tindak_html.push_str(&block("Tanggal Kontrol", &kontrol));
    tindak_html.push_str(&block("Instruksi / Anjuran", &detail.instruksi));
    tindak_html.push_str(&block("Segera Kembali Bila", &detail.segera_kembali));
    if !tindak_html.trim().is_empty() {
        sections.push(section_loinc(
            "Rencana Tindak Lanjut",
            "8653-8",
            "Hospital Discharge instructions",
            &tindak_html,
            Vec::new(),
        ));
    }

    if !detail.diet.trim().is_empty() {
        sections.push(section_loinc(
            "Diet",
            "42344-2",
            "Diet Recommendations",
            &block("Diet", &detail.diet),
            Vec::new(),
        ));
    }

    let mut summary_html = String::new();
    summary_html.push_str(&block("Pasien", &record.nama));
    summary_html.push_str(&block("No. RM", &record.rm));
    summary_html.push_str(&block("Regno", &record.regno));
    summary_html.push_str(&block("Dokter DPJP", &record.dpjp));
    summary_html.push_str(&block("Tempat Tidur / Unit", &record.tempat_tidur));
    summary_html.push_str(&block("Tanggal Masuk", &record.tgl_masuk));
    summary_html.push_str(&block("Tanggal Keluar", &record.tgl_keluar));
    summary_html.push_str(&block("Status TTD", &record.ttd));
    summary_html.push_str(&block("Tanggal Verifikasi", &record.tgl_verif));
    summary_html.push_str(&block(
        "Diagnosa (ICD-10)",
        &record.diagnosa,
    ));

    let mut payload = json!({
        "resourceType": "Composition",
        "meta": {
            "profile": [COMPOSITION_PROFILE]
        },
        "identifier": {
            "system": format!("http://sys-ids.kemkes.go.id/composition/{org_id}"),
            "use": "official",
            "value": if record.regno.trim().is_empty() { record.resume_id.trim() } else { record.regno.trim() },
        },
        "status": status,
        "type": {
            "coding": [{
                "system": LOINC_SYSTEM,
                "code": RESUME_TYPE_CODE,
                "display": RESUME_TYPE_DISPLAY,
            }]
        },
        "category": [{
            "coding": [{
                "system": LOINC_SYSTEM,
                "code": RESUME_CATEGORY_CODE,
                "display": RESUME_CATEGORY_DISPLAY,
            }]
        }],
        "subject": {
            "reference": format!("Patient/{}", record.satusehat_patient_id.trim()),
            "display": record.nama.trim(),
        },
        "encounter": {
            "reference": format!("Encounter/{}", record.satusehat_encounter_id.trim()),
        },
        "date": date_iso,
        "author": [{
            "reference": format!("Practitioner/{}", record.satusehat_practitioner_id.trim()),
            "display": record.dpjp.trim(),
        }],
        "title": title,
        "custodian": {
            "reference": format!("Organization/{org_id}"),
        },
        "extension": [{
            "url": DOCUMENT_STATUS_EXT,
            "extension": [
                {"url": "statusCode", "valueCode": status},
                {"url": "statusTime", "valueDateTime": date_iso},
            ]
        }],
        "text": {
            "status": "generated",
            "div": narrative_div(&summary_html),
        },
        "section": sections,
    });
    if !record.satusehat_composition_id.trim().is_empty()
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert(
            "id".to_owned(),
            Value::String(record.satusehat_composition_id.trim().to_owned()),
        );
    }
    payload
}

fn section_node(
    title: &str,
    system: &str,
    code: &str,
    display: &str,
    html: &str,
    entries: Vec<Value>,
    children: Vec<Value>,
) -> Value {
    let mut object = Map::new();
    object.insert("title".to_owned(), Value::String(title.to_owned()));
    object.insert(
        "code".to_owned(),
        json!({
            "coding": [{
                "system": system,
                "code": code,
                "display": display,
            }]
        }),
    );
    if !html.trim().is_empty() {
        object.insert(
            "text".to_owned(),
            json!({
                "status": "generated",
                "div": narrative_div(html),
            }),
        );
    }
    if !entries.is_empty() {
        object.insert("entry".to_owned(), Value::Array(entries));
    }
    if !children.is_empty() {
        object.insert("section".to_owned(), Value::Array(children));
    }
    Value::Object(object)
}

fn section_loinc(
    title: &str,
    code: &str,
    display: &str,
    html: &str,
    entries: Vec<Value>,
) -> Value {
    section_node(title, LOINC_SYSTEM, code, display, html, entries, Vec::new())
}

fn top_section_kemkes(title: &str, code: &str, display: &str, children: Vec<Value>) -> Value {
    section_node(
        title,
        KEMKES_TERMINOLOGY,
        code,
        display,
        "",
        Vec::new(),
        children,
    )
}

fn narrative_div(inner: &str) -> String {
    format!("<div xmlns=\"http://www.w3.org/1999/xhtml\">{inner}</div>")
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn text_to_html(value: &str) -> String {
    html_escape(value.trim())
        .replace("\r\n", "\n")
        .replace('\n', "<br/>")
}

fn block(label: &str, value: &str) -> String {
    if value.trim().is_empty() {
        return String::new();
    }
    format!(
        "<p><strong>{}:</strong><br/>{}</p>",
        html_escape(label),
        text_to_html(value)
    )
}

fn join_code_text(name: &str, code: &str) -> String {
    let name = name.trim();
    let code = code.trim();
    match (name.is_empty(), code.is_empty()) {
        (true, true) => String::new(),
        (false, true) => name.to_owned(),
        (true, false) => code.to_owned(),
        (false, false) => format!("{name} ({code})"),
    }
}

fn vital_signs(detail: &ResumeDetail) -> String {
    let mut parts = Vec::new();
    if !detail.tensi.trim().is_empty() {
        parts.push(format!("TD: {}", detail.tensi.trim()));
    }
    if !detail.nadi.trim().is_empty() {
        parts.push(format!("Nadi: {}", detail.nadi.trim()));
    }
    if !detail.nafas.trim().is_empty() {
        parts.push(format!("RR: {}", detail.nafas.trim()));
    }
    if !detail.suhu.trim().is_empty() {
        parts.push(format!("Suhu: {}", detail.suhu.trim()));
    }
    if !detail.bb.trim().is_empty() {
        parts.push(format!("BB: {}", detail.bb.trim()));
    }
    parts.join(", ")
}

fn composition_date(record: &ResumeRecord) -> String {
    let local = parse_simrs_datetime_to_iso(&record.tgl_verif)
        .or_else(|| parse_simrs_datetime_to_iso(&record.tgl_keluar))
        .or_else(|| parse_simrs_datetime_to_iso(&record.tgl_masuk))
        .or_else(|| {
            let (y, m, d, _, _, _) = audit::local_parts();
            Some(format!("{y:04}-{m:02}-{d:02}T00:00:00+07:00"))
        })
        .unwrap_or_else(|| "1970-01-01T00:00:00+07:00".to_owned());
    wib_to_utc_iso(&local).unwrap_or(local)
}

/// SATUSEHAT meminta `Composition.date` dalam UTC (`+00:00`).
fn wib_to_utc_iso(iso: &str) -> Option<String> {
    if iso.len() < 19 {
        return None;
    }
    let year = iso[0..4].parse::<i32>().ok()?;
    let month = iso[5..7].parse::<u32>().ok()?;
    let day = iso[8..10].parse::<i32>().ok()?;
    let hour = iso[11..13].parse::<i32>().ok()?;
    let minute = &iso[14..16];
    let second = &iso[17..19];
    let mut year = year;
    let mut month = month as i32;
    let mut day = day;
    let mut hour = hour - 7;
    if hour < 0 {
        hour += 24;
        day -= 1;
        if day < 1 {
            month -= 1;
            if month < 1 {
                month = 12;
                year -= 1;
            }
            day = days_in_month(year, month as u32) as i32;
        }
    }
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute}:{second}+00:00"
    ))
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            if leap { 29 } else { 28 }
        }
        _ => 31,
    }
}

fn parse_simrs_datetime_to_iso(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value == "-" || value.eq_ignore_ascii_case("null") {
        return None;
    }
    if value.len() >= 19 && value.as_bytes().get(4) == Some(&b'-') {
        if value.contains('+') || value.ends_with('Z') {
            return Some(value.to_owned());
        }
        return Some(format!("{}+07:00", &value[0..19]));
    }
    let mut parts = value.split_whitespace();
    let date_part = parts.next()?;
    let time_part = parts.next().unwrap_or("00:00:00");
    let ymd = tanggal_from(date_part)?;
    let mut time = time_part.trim().replace('.', ":");
    if time.matches(':').count() == 1 {
        time.push_str(":00");
    }
    if time.len() > 8 {
        time.truncate(8);
    }
    Some(format!("{ymd}T{time}+07:00"))
}

pub(crate) async fn find_practitioner(
    config: &SatusehatConfig,
    token: &str,
    org_id: &str,
    name: &str,
) -> Result<Option<(String, String)>, BridgeError> {
    if org_id.trim().is_empty() || name.trim().is_empty() {
        return Ok(None);
    }
    if let Some(entry) = PractitionerMapService::new().get(name) {
        return Ok(Some((entry.practitioner_id, entry.display)));
    }
    // Pencarian Practitioner langsung (`?name=`) ditolak SATUSEHAT (butuh NIK/gender +
    // birthdate). Daftar PractitionerRole per organisasi sudah memuat nama & reference
    // Practitioner sehingga bisa dicocokkan dengan nama DPJP SIMRS.
    let url = format!(
        "{SATUSEHAT_BASE}/fhir-r4/v1/PractitionerRole?organization={}&_count=1000",
        encode(org_id.trim())
    );
    let headers = vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("Accept".to_owned(), "application/json".to_owned()),
    ];
    let response = crate::pacs::ss_http::request("GET", &url, &headers, None, 30)
        .await
        .map_err(|error| {
            BridgeError::new(
                502,
                "SATUSEHAT_CONNECTION",
                format!("Koneksi ke API SatuSehat gagal: {error}"),
            )
        })?;
    if !(200..300).contains(&response.status) {
        return Err(BridgeError::new(
            502,
            "SATUSEHAT_API_ERROR",
            format!(
                "Gagal mengambil daftar PractitionerRole organisasi (HTTP {}).",
                response.status
            ),
        ));
    }
    let Ok(value) = serde_json::from_str::<Value>(&response.body) else {
        return Ok(None);
    };
    let Some(entries) = value.get("entry").and_then(Value::as_array) else {
        return Ok(None);
    };
    let target = normalize_name(name);
    let mut fallback = None;
    for entry in entries {
        let Some(resource) = entry.get("resource") else {
            continue;
        };
        let practitioner = resource.get("practitioner");
        let Some(reference) = practitioner
            .and_then(|item| item.get("reference"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let id = reference
            .rsplit('/')
            .next()
            .unwrap_or("")
            .trim()
            .to_owned();
        if id.is_empty() {
            continue;
        }
        let display = practitioner
            .and_then(|item| item.get("display"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let display_norm = normalize_name(&display);
        if display_norm.is_empty() {
            continue;
        }
        if display_norm == target
            || target.contains(&display_norm)
            || display_norm.contains(&target)
        {
            let _ = PractitionerMapService::new().save(
                name,
                "",
                &id,
                &display,
                "practitioner_role",
            );
            return Ok(Some((id, display)));
        }
        let display_tokens: Vec<&str> = display_norm.split_whitespace().collect();
        let target_tokens: Vec<&str> = target.split_whitespace().collect();
        let tokens_match = !display_tokens.is_empty()
            && display_tokens
                .iter()
                .all(|token| target_tokens.contains(token));
        if tokens_match && fallback.is_none() {
            fallback = Some((id, display));
        }
    }
    if let Some((id, display)) = fallback {
        let _ = PractitionerMapService::new().save(name, "", &id, &display, "practitioner_role");
        return Ok(Some((id, display)));
    }
    // Fallback: cari NIK dokter di SIMRS Personalia lalu lookup Practitioner SATUSEHAT by NIK.
    let mut doctor_nik = String::new();
    if let Ok(Some(nik)) = satusehat::simrs_doctor_nik(config, name).await {
        doctor_nik = nik.clone();
        if let Some((id, display)) = satusehat::satusehat_practitioner_by_nik(token, &nik).await? {
            let _ = PractitionerMapService::new().save(name, &nik, &id, &display, "nik_simrs");
            return Ok(Some((id, display)));
        }
    }
    let _ = NikNotFoundService::new().record(
        name,
        "",
        &doctor_nik,
        "NIK_NOT_FOUND",
        "Practitioner IHS dokter tidak ditemukan",
        true,
        "",
    );
    Ok(None)
}

fn normalize_name(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

async fn find_conditions(
    token: &str,
    encounter_id: &str,
    ihs: &str,
    desired_codes: &[String],
) -> Result<Vec<String>, BridgeError> {
    let mut urls = vec![format!(
        "{SATUSEHAT_BASE}/fhir-r4/v1/Condition?encounter={}&_count=100",
        encode(&format!("Encounter/{encounter_id}"))
    )];
    if !ihs.trim().is_empty() {
        urls.push(format!(
            "{SATUSEHAT_BASE}/fhir-r4/v1/Condition?subject={}&_count=200",
            encode(&format!("Patient/{ihs}"))
        ));
    }
    let desired: Vec<String> = desired_codes
        .iter()
        .map(|code| normalize_code(code))
        .filter(|code| !code.is_empty())
        .collect();

    for (index, url) in urls.iter().enumerate() {
        let is_encounter_query = index == 0;
        let headers = vec![
            ("Authorization".to_owned(), format!("Bearer {token}")),
            ("Accept".to_owned(), "application/json".to_owned()),
        ];
        let response = crate::pacs::ss_http::request("GET", url, &headers, None, 30)
            .await
            .map_err(|error| {
                BridgeError::new(
                    502,
                    "SATUSEHAT_CONNECTION",
                    format!("Koneksi ke API SatuSehat gagal: {error}"),
                )
            })?;
        if !(200..300).contains(&response.status) {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(&response.body) else {
            continue;
        };
        let Some(entries) = value.get("entry").and_then(Value::as_array) else {
            continue;
        };
        let mut resources: Vec<(String, Vec<String>)> = Vec::new();
        for entry in entries {
            let Some(resource) = entry.get("resource") else {
                continue;
            };
            let Some(id) = resource
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            else {
                continue;
            };
            if !encounter_id.trim().is_empty() {
                let reference = resource
                    .get("encounter")
                    .and_then(|enc| enc.get("reference"))
                    .and_then(Value::as_str);
                match reference {
                    Some(reference) if reference.contains(encounter_id.trim()) => {}
                    _ => continue,
                }
            }
            resources.push((id.to_owned(), condition_codes(resource)));
        }
        if resources.is_empty() {
            continue;
        }
        let mut matched: Vec<String> = Vec::new();
        for code in &desired {
            for (id, codes) in &resources {
                if codes
                    .iter()
                    .any(|item| item == code || item.starts_with(code) || code.starts_with(item))
                {
                    if !matched.contains(id) {
                        matched.push(id.clone());
                    }
                    break;
                }
            }
        }
        if matched.is_empty() && is_encounter_query {
            matched = resources.iter().map(|(id, _)| id.clone()).collect();
        }
        if !matched.is_empty() {
            return Ok(matched);
        }
    }
    Ok(Vec::new())
}

fn condition_codes(resource: &Value) -> Vec<String> {
    let mut codes = Vec::new();
    if let Some(coding) = resource
        .get("code")
        .and_then(|code| code.get("coding"))
        .and_then(Value::as_array)
    {
        for item in coding {
            if let Some(code) = item.get("code").and_then(Value::as_str) {
                let code = normalize_code(code);
                if !code.is_empty() {
                    codes.push(code);
                }
            }
        }
    }
    codes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_sync_dahulukan_pending_sebelum_error() {
        let records = vec![
            ResumeRecord {
                id: 1,
                tanggal: "2026-12-20".to_owned(),
                satusehat_sync_status: "error".to_owned(),
                satusehat_sync_message:
                    "Encounter SATUSEHAT belum tersedia untuk Regno A1 (No. RM A1).".to_owned(),
                ..ResumeRecord::default()
            },
            ResumeRecord {
                id: 2,
                tanggal: "2026-12-20".to_owned(),
                satusehat_sync_status: "error".to_owned(),
                satusehat_sync_message:
                    "Diagnosa (ICD-10) E-Resume kosong — Encounter finished wajib memiliki diagnosis."
                        .to_owned(),
                ..ResumeRecord::default()
            },
            ResumeRecord {
                id: 3,
                tanggal: "2026-12-20".to_owned(),
                satusehat_sync_status: "pending".to_owned(),
                ..ResumeRecord::default()
            },
            ResumeRecord {
                id: 4,
                tanggal: "2026-12-20".to_owned(),
                satusehat_sync_status: "pending".to_owned(),
                ..ResumeRecord::default()
            },
            ResumeRecord {
                id: 5,
                tanggal: "2026-12-20".to_owned(),
                satusehat_sync_status: "error".to_owned(),
                satusehat_sync_message:
                    "Encounter SATUSEHAT belum tersedia untuk Regno A5 (No. RM A5).".to_owned(),
                ..ResumeRecord::default()
            },
        ];
        assert_eq!(
            auto_sync_target_ids(&records, "2026-12-14", "2026-12-20", 3),
            vec![3, 4, 1]
        );
        assert_eq!(
            auto_sync_target_ids(&records, "2026-12-14", "2026-12-20", 0),
            vec![3, 4, 1, 5]
        );
    }

    #[test]
    fn parses_resume_row_columns() {
        let row = json!([
            "",
            "A261104367",
            "A050790",
            "DAYI BINTI WASDI",
            "dr. Surya Wijaya, Sp.A",
            "NICU-NICU DENGAN VENTILATOR-1-NICU",
            "12/11/2026",
            "01/12/2026",
            "25991",
            "2026-12-01 15:41:11",
            "1",
            "BPJS KESEHATAN",
            null,
            "113",
            "0",
            "Sudah",
            "10/12/2026 15:18:17",
            "P22.1, Z38.0"
        ]);
        let parsed = parse_resume_row(&row).expect("row E-Resume valid");
        assert_eq!(parsed.resume_id, "25991");
        assert_eq!(parsed.rm, "A050790");
        assert!(parsed.verif);
        assert_eq!(parsed.ttd, "Sudah");
        assert_eq!(parsed.tanggal, "2026-12-01");
        assert_eq!(parsed.diagnosa, "P22.1, Z38.0");
    }

    #[test]
    fn parses_resume_detail_js_values_and_codes() {
        let html = r#"
            <script>
            $('#riwayat_penyakit_rnp').val('Riwayat\nbayi lahir SC');
            $('#diagnosa_utama_rnp').val(`Transient tachypnea`);
            $('#icd10_du').select2('data', {id: 'P221', text: 'P221 - Transient'});
            $('#diagnosa_sekunder_rnp1').val("Sindrom Down");
            $('#icd10_ds1').select2('data',{id: 'Q909', text: `Q909 - Down's`});
            $('#alasanpulang_rnp5').prop('checked', true);
            $('#alasanpulanglainya_rnp').val("membaik");
            $('#tgl_kontrolpoli').val('08/12/2026');
            </script>
        "#;
        let detail = parse_resume_detail(html);
        assert_eq!(detail.riwayat_penyakit, "Riwayat\nbayi lahir SC");
        assert_eq!(detail.diagnosa_utama, "Transient tachypnea");
        assert_eq!(detail.icd10_utama, "P221");
        assert_eq!(detail.diagnosa_sekunder.len(), 1);
        assert_eq!(detail.diagnosa_sekunder[0]["icd10"], "Q909");
        assert_eq!(detail.alasan_pulang, "Lain - Lain: membaik");
        assert_eq!(detail.tgl_kontrol, "08/12/2026");
    }

    #[test]
    fn formats_icd9_and_parses_vital_signs() {
        assert_eq!(format_icd9_code("9918"), "99.18");
        assert_eq!(format_icd9_code("9393"), "93.93");
        assert_eq!(format_icd9_code("89.52"), "89.52");
        assert_eq!(parse_bp("120/80"), Some((120.0, 80.0)));
        assert_eq!(parse_bp("---/80"), None);
        assert_eq!(parse_number("36,40"), Some(36.4));
        assert_eq!(parse_number("0.00"), None);
        assert_eq!(prognosis_snomed("cukup").0, "65872000");
        assert_eq!(prognosis_snomed("membaik").0, "170968001");
    }

    #[test]
    fn parses_kajian_awal_pdf_text_to_items() {
        let text = "RSMPP/F.RM.002h/Rev.00\nPengkajian Awal Medis\nRawat Inap\n\
Nama Pasien : MELAWATI\nNo. RM : A050773\nTanggal Lahir : 11/11/2026\n\
I. KELUHAN UTAMA\n Bayi sesak nafas\nII. RIWAYAT PENYAKIT SEKARANG\n\
 Sejak pagi hari\n15/12/2026 17:25:23Jl. Raya Patrol, Indramayu";
        let items = parse_kajian_items(text);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["linkId"], "I");
        assert_eq!(items[0]["text"], "KELUHAN UTAMA");
        assert_eq!(items[0]["answer"][0]["valueString"], "Bayi sesak nafas");
        assert_eq!(items[1]["linkId"], "II");
        assert_eq!(items[1]["answer"][0]["valueString"], "Sejak pagi hari");
    }

    #[test]
    fn builds_composition_payload_with_conditions() {
        let config = SatusehatConfig {
            org_id: "100149111".to_owned(),
            ..SatusehatConfig::default()
        };
        let record = ResumeRecord {
            resume_id: "25991".to_owned(),
            regno: "A261104367".to_owned(),
            rm: "A050790".to_owned(),
            nama: "DAYI BINTI WASDI".to_owned(),
            dpjp: "dr. Surya Wijaya, Sp.A".to_owned(),
            tgl_masuk: "12/11/2026".to_owned(),
            tgl_keluar: "01/12/2026".to_owned(),
            ttd: "Sudah".to_owned(),
            tgl_verif: "10/12/2026 15:18:17".to_owned(),
            verif: true,
            satusehat_patient_id: "P00987486282".to_owned(),
            satusehat_encounter_id: "enc-1".to_owned(),
            satusehat_practitioner_id: "N10000001".to_owned(),
            ..ResumeRecord::default()
        };
        let payload = build_composition_payload(&config, &record, &["cond-1".to_owned()]);
        assert_eq!(payload["resourceType"], "Composition");
        assert_eq!(payload["status"], "final");
        assert_eq!(payload["subject"]["reference"], "Patient/P00987486282");
        assert_eq!(payload["encounter"]["reference"], "Encounter/enc-1");
        assert_eq!(payload["date"], "2026-12-10T08:18:17+00:00");
        assert_eq!(payload["identifier"]["value"], "A261104367");
        assert_eq!(payload["type"]["coding"][0]["code"], "34105-7");
        assert_eq!(payload["category"][0]["coding"][0]["code"], "LP173421-1");
        assert_eq!(payload["extension"][0]["extension"][0]["valueCode"], "final");
    }
}
