use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::pacs::audit;
use crate::pacs::eresume::{self, ResumeService};
use crate::pacs::error::BridgeError;
use crate::pacs::immunization::{self, KfaCandidate, KfaMapping};
use crate::pacs::kfa_master::{KfaMasterService, KfaMasterStore};
use crate::pacs::orthanc::encode;
use crate::pacs::paths;
use crate::pacs::prognas::extract_fhir_error;
use crate::pacs::satusehat::{self, SatusehatApi, SatusehatConfig};

const SATUSEHAT_BASE: &str = "https://api-satusehat.kemkes.go.id";
const KFA_SYSTEM: &str = "http://sys-ids.kemkes.go.id/kfa";
const MEDICATION_PROFILE: &str = "https://fhir.kemkes.go.id/r4/StructureDefinition/Medication";
const MEDICATION_REQUEST_PROFILE: &str =
    "https://fhir.kemkes.go.id/r4/StructureDefinition/MedicationRequest";
const MEDICATION_DISPENSE_PROFILE: &str =
    "https://fhir.kemkes.go.id/r4/StructureDefinition/MedicationDispense";
const MEDICATION_STATEMENT_PROFILE: &str =
    "https://fhir.kemkes.go.id/r4/StructureDefinition/MedicationStatement";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DrugRecord {
    pub id: u64,
    #[serde(default)]
    pub resume_record_id: u64,
    #[serde(default)]
    pub resume_id: String,
    #[serde(default)]
    pub regno: String,
    #[serde(default)]
    pub rm: String,
    #[serde(default)]
    pub pasien: String,
    #[serde(default)]
    pub dokter: String,
    #[serde(default)]
    pub tanggal: String,
    #[serde(default)]
    pub jenis: String,
    /// Sumber data: kosong/`eresume` (obat E-Resume) atau `rm_digital` (riwayat resep RM Digital).
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub nota: String,
    #[serde(default)]
    pub effective_date: String,
    #[serde(default)]
    pub nama_obat: String,
    #[serde(default)]
    pub jumlah: String,
    #[serde(default)]
    pub dosis: String,
    #[serde(default)]
    pub frekuensi: String,
    #[serde(default)]
    pub cara_pemberian: String,
    #[serde(default)]
    pub satusehat_medication_id: String,
    #[serde(default)]
    pub satusehat_medication_request_id: String,
    #[serde(default)]
    pub satusehat_medication_dispense_id: String,
    #[serde(default)]
    pub satusehat_medication_statement_id: String,
    #[serde(default)]
    pub satusehat_kfa_code: String,
    #[serde(default)]
    pub satusehat_kfa_name: String,
    #[serde(default)]
    pub satusehat_kfa_brand: String,
    #[serde(default)]
    pub satusehat_kfa_type: String,
    #[serde(default)]
    pub satusehat_kfa_source: String,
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
struct DrugStore {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    records: Vec<DrugRecord>,
    #[serde(default)]
    kfa_map: BTreeMap<String, KfaMapping>,
}

pub struct MedicationService {
    path: PathBuf,
}

impl Default for MedicationService {
    fn default() -> Self {
        Self::new()
    }
}

impl MedicationService {
    pub fn new() -> Self {
        Self {
            path: paths::medication_file(),
        }
    }

    fn load(&self) -> DrugStore {
        let Ok(raw) = std::fs::read_to_string(&self.path) else {
            return DrugStore::default();
        };
        serde_json::from_str::<DrugStore>(&raw).unwrap_or_default()
    }

    fn save(&self, store: &DrugStore) -> Result<(), BridgeError> {
        paths::ensure_parent(&self.path);
        let json = serde_json::to_string_pretty(store).map_err(|error| {
            BridgeError::internal(format!("Gagal encode data Medication: {error}"))
        })?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, format!("{json}\n")).map_err(|_| {
            BridgeError::internal("Tidak bisa menulis data Medication (cek izin folder data/)")
        })?;
        if std::fs::rename(&tmp, &self.path).is_err() {
            let _ = std::fs::remove_file(&self.path);
            std::fs::rename(&tmp, &self.path)
                .map_err(|_| BridgeError::internal("Tidak bisa menyimpan data Medication"))?;
        }
        Ok(())
    }

    pub fn list_for_resume(&self, resume_record_id: u64) -> Vec<Value> {
        self.load()
            .records
            .iter()
            .filter(|rec| rec.resume_record_id == resume_record_id)
            .map(record_value)
            .collect()
    }

    pub fn get(&self, id: u64) -> Option<DrugRecord> {
        self.load().records.into_iter().find(|rec| rec.id == id)
    }

    pub fn all_records(&self) -> Vec<Value> {
        self.load().records.iter().map(record_value).collect()
    }

    /// Cocokkan nama obat SIMRS dengan master KFA lokal (`data/kfa-master.json`).
    pub fn match_kfa_with_master(&self, force: bool) -> Result<Value, BridgeError> {
        let master_service = KfaMasterService::new();
        let master = master_service.load().ok_or_else(|| {
            BridgeError::validation(
                "Master KFA belum di-download. Klik \"Download KFA\" terlebih dahulu.",
            )
        })?;
        let mut store = self.load();
        let mut names: Vec<String> = Vec::new();
        for record in &store.records {
            let name = record.nama_obat.trim().to_owned();
            if name.is_empty() {
                continue;
            }
            if !force && !record.satusehat_kfa_code.trim().is_empty() {
                continue;
            }
            if !names.iter().any(|item| item == &name) {
                names.push(name);
            }
        }
        let mut matched_names = Vec::new();
        let mut unmatched_names: Vec<String> = Vec::new();
        for name in &names {
            let key = obat_key(name);
            if !force && store.kfa_map.contains_key(&key) {
                // sudah punya mapping di cache; tetap pastikan record terisi
                continue;
            }
            if let Some(mapping) = resolve_drug_kfa_local(&master, name) {
                store.kfa_map.insert(key, mapping);
                matched_names.push(name.clone());
            } else {
                unmatched_names.push(name.clone());
            }
        }
        apply_kfa_map_to_records(&mut store);
        for record in &mut store.records {
            if !record.satusehat_kfa_code.trim().is_empty()
                && record.satusehat_sync_status == "waiting_kfa"
            {
                record.satusehat_sync_status = "pending".to_owned();
                record.satusehat_sync_message =
                    "Mapping KFA terisi dari master lokal — siap sinkron.".to_owned();
                record.updated_at = audit::now_rfc3339();
            }
        }
        let mapped_records = store
            .records
            .iter()
            .filter(|record| !record.satusehat_kfa_code.trim().is_empty())
            .count();
        let unmapped_records = store.records.len().saturating_sub(mapped_records);
        self.save(&store)?;
        Ok(json!({
            "success": true,
            "master_total": master.total.max(master.items.len()),
            "master_downloaded_at": master.downloaded_at,
            "checked_names": names.len(),
            "matched_names": matched_names,
            "unmatched_names": unmatched_names,
            "matched_count": matched_names.len(),
            "unmatched_count": unmatched_names.len(),
            "mapped_records": mapped_records,
            "unmapped_records": unmapped_records,
            "total_records": store.records.len(),
        }))
    }

    pub async fn fetch_for_resume(
        &self,
        resume_record_id: u64,
        user: &str,
    ) -> Result<Value, BridgeError> {
        let Some(resume) = ResumeService::new().get(resume_record_id) else {
            return Err(BridgeError::not_found(
                "NOT_FOUND",
                "Data E-Resume tidak ditemukan.",
            ));
        };
        if resume.resume_id.trim().is_empty() {
            return Err(BridgeError::validation("Resume ID SIMRS kosong."));
        }
        let config = SatusehatConfig::load();
        let rows = satusehat::simrs_eresume_drugs(&config, &resume.resume_id).await?;
        let now = audit::now_rfc3339();
        let mut store = self.load();
        let mut inserted = 0usize;
        let mut updated = 0usize;
        let mut seen = HashSet::new();
        for row in &rows {
            let key = format!("{}|{}", row.jenis, obat_key(&row.nama));
            if !seen.insert(key) {
                continue;
            }
            if let Some(existing) = store.records.iter_mut().find(|rec| {
                rec.resume_record_id == resume_record_id
                    && rec.jenis == row.jenis
                    && obat_key(&rec.nama_obat) == obat_key(&row.nama)
            }) {
                if apply_row(existing, &resume, row) {
                    existing.updated_at = now.clone();
                    existing.updated_by = user.to_owned();
                    if existing.satusehat_sync_status == "synced" {
                        existing.satusehat_sync_status = "pending".to_owned();
                        existing.satusehat_sync_message =
                            "Data obat SIMRS berubah — perlu sinkron ulang.".to_owned();
                    }
                    updated += 1;
                }
                continue;
            }
            store.next_id += 1;
            let id = store.next_id;
            let mut record = DrugRecord {
                id,
                resume_record_id,
                satusehat_sync_status: "pending".to_owned(),
                created_at: now.clone(),
                updated_at: now.clone(),
                created_by: user.to_owned(),
                updated_by: user.to_owned(),
                ..DrugRecord::default()
            };
            apply_row(&mut record, &resume, row);
            store.records.push(record);
            inserted += 1;
        }

        let mut kfa_resolved = 0usize;
        let mut kfa_unmapped = 0usize;
        if let Some(api) = SatusehatApi::from_config(&config) {
            if let Ok(token) = api.token().await {
                let names: Vec<String> = store
                    .records
                    .iter()
                    .filter(|rec| rec.resume_record_id == resume_record_id)
                    .map(|rec| rec.nama_obat.trim().to_owned())
                    .filter(|name| !name.is_empty())
                    .collect();
                for name in names {
                    let key = obat_key(&name);
                    if store.kfa_map.contains_key(&key) {
                        continue;
                    }
                    match resolve_drug_kfa_auto(&token, &name).await {
                        Ok(Some(mapping)) => {
                            store.kfa_map.insert(key, mapping);
                            kfa_resolved += 1;
                        }
                        _ => kfa_unmapped += 1,
                    }
                }
            }
        }
        apply_kfa_map_to_records(&mut store);
        self.save(&store)?;
        Ok(json!({
            "success": true,
            "resume_id": resume.resume_id,
            "fetched": rows.len(),
            "inserted": inserted,
            "updated": updated,
            "skipped": rows.len().saturating_sub(seen.len()),
            "kfa_resolved": kfa_resolved,
            "kfa_unmapped": kfa_unmapped,
            "items": self.list_for_resume(resume_record_id),
        }))
    }

    /// Ambil riwayat pemberian obat dari RM Digital SIMRS untuk pasien E-Resume ini.
    pub async fn fetch_rm_digital_for_resume(
        &self,
        resume_record_id: u64,
        user: &str,
    ) -> Result<Value, BridgeError> {
        let Some(resume) = ResumeService::new().get(resume_record_id) else {
            return Err(BridgeError::not_found(
                "NOT_FOUND",
                "Data E-Resume tidak ditemukan.",
            ));
        };
        if resume.rm.trim().is_empty() || resume.regno.trim().is_empty() {
            return Err(BridgeError::validation("RM / Regno E-Resume kosong."));
        }
        let config = SatusehatConfig::load();
        let rows =
            satusehat::simrs_rm_digital_drugs(&config, &resume.rm, &resume.regno).await?;
        let now = audit::now_rfc3339();
        let mut store = self.load();
        let mut inserted = 0usize;
        let mut updated = 0usize;
        let mut seen = HashSet::new();
        for row in &rows {
            let key = format!(
                "{}|{}|{}|{}",
                obat_key(&row.obat),
                row.nota.trim(),
                row.tanggal.trim(),
                row.dosis.trim()
            );
            if !seen.insert(key) {
                continue;
            }
            if let Some(existing) = store.records.iter_mut().find(|rec| {
                rec.resume_record_id == resume_record_id
                    && rec.source == "rm_digital"
                    && obat_key(&rec.nama_obat) == obat_key(&row.obat)
                    && rec.nota.trim() == row.nota.trim()
                    && rec.effective_date.trim() == row.tanggal.trim()
                    && rec.dosis.trim() == row.dosis.trim()
            }) {
                if apply_rm_row(existing, &resume, row) {
                    existing.updated_at = now.clone();
                    existing.updated_by = user.to_owned();
                    if existing.satusehat_sync_status == "synced" {
                        existing.satusehat_sync_status = "pending".to_owned();
                        existing.satusehat_sync_message =
                            "Data obat RM Digital SIMRS berubah — perlu sinkron ulang."
                                .to_owned();
                    }
                    updated += 1;
                }
                continue;
            }
            store.next_id += 1;
            let id = store.next_id;
            let mut record = DrugRecord {
                id,
                resume_record_id,
                source: "rm_digital".to_owned(),
                satusehat_sync_status: "pending".to_owned(),
                created_at: now.clone(),
                updated_at: now.clone(),
                created_by: user.to_owned(),
                updated_by: user.to_owned(),
                ..DrugRecord::default()
            };
            apply_rm_row(&mut record, &resume, row);
            store.records.push(record);
            inserted += 1;
        }

        let mut kfa_resolved = 0usize;
        let mut kfa_unmapped = 0usize;
        if let Some(api) = SatusehatApi::from_config(&config) {
            if let Ok(token) = api.token().await {
                let names: Vec<String> = store
                    .records
                    .iter()
                    .filter(|rec| {
                        rec.resume_record_id == resume_record_id && rec.source == "rm_digital"
                    })
                    .map(|rec| rec.nama_obat.trim().to_owned())
                    .filter(|name| !name.is_empty())
                    .collect();
                for name in names {
                    let key = obat_key(&name);
                    if store.kfa_map.contains_key(&key) {
                        continue;
                    }
                    match resolve_drug_kfa_auto(&token, &name).await {
                        Ok(Some(mapping)) => {
                            store.kfa_map.insert(key, mapping);
                            kfa_resolved += 1;
                        }
                        _ => kfa_unmapped += 1,
                    }
                }
            }
        }
        apply_kfa_map_to_records(&mut store);
        self.save(&store)?;
        let items: Vec<Value> = self
            .list_for_resume(resume_record_id)
            .into_iter()
            .filter(|item| item.get("source").and_then(Value::as_str) == Some("rm_digital"))
            .collect();
        Ok(json!({
            "success": true,
            "resume_id": resume.resume_id,
            "fetched": rows.len(),
            "inserted": inserted,
            "updated": updated,
            "skipped": rows.len().saturating_sub(seen.len()),
            "kfa_resolved": kfa_resolved,
            "kfa_unmapped": kfa_unmapped,
            "items": items,
        }))
    }

    /// Kirim riwayat obat RM Digital sebagai `MedicationStatement` SATUSEHAT.
    pub async fn sync_statements_for_resume(
        &self,
        resume_record_id: u64,
        ids: &[u64],
        limit: usize,
        user: &str,
    ) -> Result<Value, BridgeError> {
        let Some(resume) = ResumeService::new().get(resume_record_id) else {
            return Err(BridgeError::not_found(
                "NOT_FOUND",
                "Data E-Resume tidak ditemukan.",
            ));
        };
        let store = self.load();
        let mut targets: Vec<u64> = if !ids.is_empty() {
            ids.to_vec()
        } else {
            store
                .records
                .iter()
                .filter(|rec| {
                    rec.resume_record_id == resume_record_id
                        && rec.source == "rm_digital"
                        && (rec.satusehat_sync_status != "synced"
                            || rec.satusehat_medication_statement_id.trim().is_empty())
                })
                .map(|rec| rec.id)
                .collect()
        };
        if limit > 0 && targets.len() > limit {
            targets.truncate(limit);
        }
        let config = SatusehatConfig::load();
        let mut kfa_map = store.kfa_map.clone();
        let mut synced = 0usize;
        let mut failed = 0usize;
        let mut results = Vec::new();
        for id in targets {
            let Some(mut record) = store.records.iter().find(|rec| rec.id == id).cloned() else {
                continue;
            };
            if record.source != "rm_digital" {
                continue;
            }
            let prior_action = if record
                .satusehat_medication_statement_id
                .trim()
                .is_empty()
            {
                "POST"
            } else {
                "PUT"
            };
            self.set_sync_state(id, "syncing", "", user)?;
            match sync_statement(&config, &resume, &mut record, &mut kfa_map).await {
                Ok(hit) => {
                    record.satusehat_sync_status = "synced".to_owned();
                    record.satusehat_sync_message = hit.message.clone();
                    record.satusehat_synced_at = audit::now_rfc3339();
                    record.updated_at = audit::now_rfc3339();
                    record.updated_by = user.to_owned();
                    let log = json!({
                        "ts": audit::now_rfc3339(),
                        "action": hit.action,
                        "http_status": hit.http_status,
                        "success": true,
                        "message": hit.message,
                        "medication_statement_id": record.satusehat_medication_statement_id,
                        "user": user,
                    });
                    self.persist(&record, log, &kfa_map)?;
                    synced += 1;
                    results.push(json!({
                        "id": id,
                        "nama_obat": record.nama_obat,
                        "dosis": record.dosis,
                        "effective_date": record.effective_date,
                        "action": "synced",
                        "medication_statement_id": record.satusehat_medication_statement_id,
                        "message": record.satusehat_sync_message,
                    }));
                }
                Err((http_status, message)) => {
                    let status = if message.contains("Kode KFA") {
                        "waiting_kfa"
                    } else {
                        "error"
                    };
                    record.satusehat_sync_status = status.to_owned();
                    record.satusehat_sync_message = message.clone();
                    record.updated_at = audit::now_rfc3339();
                    record.updated_by = user.to_owned();
                    let log = json!({
                        "ts": audit::now_rfc3339(),
                        "action": prior_action,
                        "http_status": http_status,
                        "success": false,
                        "status": status,
                        "message": message,
                        "medication_statement_id": record.satusehat_medication_statement_id,
                        "user": user,
                    });
                    self.persist(&record, log, &kfa_map)?;
                    failed += 1;
                    results.push(json!({
                        "id": id,
                        "nama_obat": record.nama_obat,
                        "dosis": record.dosis,
                        "effective_date": record.effective_date,
                        "action": "failed",
                        "message": message,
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

    /// Tarik obat E-Resume + riwayat RM Digital untuk E-Resume siap kirim, lalu sinkronkan pending.
    pub async fn auto_sync(
        &self,
        days: u32,
        dry_run: bool,
        limit: usize,
    ) -> Result<Value, BridgeError> {
        let (from_dmy, to_dmy) = satusehat::date_window(days.max(1));
        let from_ymd = eresume::normalize_ymd(&from_dmy);
        let to_ymd = eresume::normalize_ymd(&to_dmy);
        let resume_service = ResumeService::new();
        let list = resume_service.list(&eresume::ResumeFilter::default());
        let mut recent_ids: Vec<u64> = list
            .iter()
            .filter_map(|row| {
                let id = row.get("id").and_then(Value::as_u64)?;
                let tanggal = row
                    .get("tanggal")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let date = if !tanggal.trim().is_empty() {
                    tanggal
                } else {
                    row.get("tgl_keluar").and_then(Value::as_str).unwrap_or("")
                };
                if date < from_ymd.as_str() || date > to_ymd.as_str() {
                    return None;
                }
                let encounter = row
                    .get("satusehat_encounter_id")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let patient = row
                    .get("satusehat_patient_id")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if encounter.trim().is_empty() || patient.trim().is_empty() {
                    return None;
                }
                Some(id)
            })
            .collect();
        recent_ids.truncate(100);

        let mut fetch_fetched = 0u64;
        let mut fetch_inserted = 0u64;
        let mut fetch_updated = 0u64;
        let mut fetch_errors = 0u64;
        let mut fetch_items = Vec::new();
        if !dry_run {
            for resume_id in &recent_ids {
                match self.fetch_for_resume(*resume_id, "cron").await {
                    Ok(value) => accumulate_med_fetch(
                        *resume_id,
                        "eresume",
                        &value,
                        &mut fetch_fetched,
                        &mut fetch_inserted,
                        &mut fetch_updated,
                        &mut fetch_items,
                    ),
                    Err(error) => {
                        fetch_errors += 1;
                        fetch_items.push(json!({
                            "resume_record_id": resume_id,
                            "source": "eresume",
                            "success": false,
                            "message": error.message,
                        }));
                    }
                }
            }
        }

        let recent_set: HashSet<u64> = recent_ids.into_iter().collect();
        let store = self.load();
        // Worker otomatis fokus ke obat E-Resume; riwayat RM Digital tetap bisa disinkron manual.
        let mut ranked: Vec<(u8, u64, u64, bool)> = store
            .records
            .iter()
            .filter(|rec| {
                rec.source != "rm_digital"
                    && recent_set.contains(&rec.resume_record_id)
                    && rec.satusehat_sync_status != "waiting_kfa"
                    && !(rec.satusehat_sync_status == "error"
                        && crate::pacs::retry::is_permanent_error(&rec.satusehat_sync_message))
                    && (rec.satusehat_sync_status != "synced"
                        || rec.satusehat_medication_request_id.trim().is_empty())
            })
            .map(|rec| {
                let priority = if rec.satusehat_sync_status == "error" {
                    1
                } else {
                    0
                };
                (priority, rec.id, rec.resume_record_id, false)
            })
            .collect();
        ranked.sort_by_key(|(priority, id, _, _)| (*priority, *id));
        let mut targets: Vec<(u64, u64, bool)> = ranked
            .into_iter()
            .map(|(_, id, resume_id, is_statement)| (id, resume_id, is_statement))
            .collect();
        let sync_limit = if limit > 0 { limit } else { 25 };
        targets.truncate(sync_limit);

        let mut synced = 0usize;
        let mut failed = 0usize;
        let mut waiting_kfa = 0usize;
        let mut results = Vec::new();
        for (id, resume_id, is_statement) in targets {
            if dry_run {
                results.push(json!({
                    "id": id,
                    "resume_record_id": resume_id,
                    "action": "dry-run-sync",
                    "source": if is_statement { "rm_digital" } else { "eresume" },
                }));
                continue;
            }
            let outcome = if is_statement {
                self.sync_statements_for_resume(resume_id, &[id], 1, "cron")
                    .await
            } else {
                self.sync_for_resume(resume_id, &[id], 1, "cron").await
            };
            match outcome {
                Ok(value) => {
                    let did_sync = value
                        .get("synced")
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                        > 0;
                    let item = value
                        .get("results")
                        .and_then(Value::as_array)
                        .and_then(|items| items.first())
                        .cloned()
                        .unwrap_or(Value::Null);
                    let message = item
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    if did_sync {
                        synced += 1;
                    } else if message.contains("Kode KFA") {
                        waiting_kfa += 1;
                    } else {
                        failed += 1;
                    }
                    results.push(json!({
                        "id": id,
                        "resume_record_id": resume_id,
                        "source": if is_statement { "rm_digital" } else { "eresume" },
                        "action": if did_sync { "synced" } else if message.contains("Kode KFA") { "waiting-kfa" } else { "failed" },
                        "message": message,
                    }));
                }
                Err(error) => {
                    if error.message.contains("Kode KFA") {
                        waiting_kfa += 1;
                    } else {
                        failed += 1;
                    }
                    results.push(json!({
                        "id": id,
                        "resume_record_id": resume_id,
                        "source": if is_statement { "rm_digital" } else { "eresume" },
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
            "fetch": {
                "resumes": recent_set.len(),
                "fetched": fetch_fetched,
                "inserted": fetch_inserted,
                "updated": fetch_updated,
                "errors": fetch_errors,
                "items": fetch_items,
            },
            "synced": synced,
            "failed": failed,
            "waiting_kfa": waiting_kfa,
            "results": results,
        }))
    }

    pub async fn set_kfa_mapping(
        &self,
        id: u64,
        kfa_code: &str,
        kfa_name: &str,
        kfa_brand: &str,
        kfa_type: &str,
        user: &str,
    ) -> Result<Value, BridgeError> {
        let mut store = self.load();
        let Some(record) = store.records.iter().find(|rec| rec.id == id).cloned() else {
            return Err(BridgeError::not_found(
                "NOT_FOUND",
                "Data obat tidak ditemukan.",
            ));
        };
        let config = SatusehatConfig::load();
        let name = record.nama_obat.trim().to_owned();
        let key = obat_key(&name);
        let mapping = if kfa_code.trim().is_empty() {
            let api = SatusehatApi::from_config(&config).ok_or_else(|| {
                BridgeError::validation(
                    "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi.",
                )
            })?;
            let token = api.token().await?;
            resolve_drug_kfa_auto(&token, &name)
                .await
                .map_err(|message| BridgeError::new(502, "KFA_SEARCH_FAILED", message))?
                .ok_or_else(|| {
                    BridgeError::validation(format!(
                        "Kode KFA untuk obat \"{name}\" tidak ditemukan otomatis."
                    ))
                })?
        } else {
            let code = kfa_code.trim().to_owned();
            let mut display_name = kfa_name.trim().to_owned();
            let mut brand = kfa_brand.trim().to_owned();
            let mut product_type = kfa_type.trim().to_owned();
            if display_name.is_empty() {
                if let Some(api) = SatusehatApi::from_config(&config) {
                    if let Ok(token) = api.token().await {
                        if let Ok(items) = immunization::kfa_search(&token, &code, 10).await {
                            if let Some(found) =
                                items.into_iter().find(|item| item.kfa_code == code)
                            {
                                display_name = found.name;
                                brand = found.brand;
                                product_type = found.product_type;
                            }
                        }
                    }
                }
            }
            if display_name.is_empty() {
                return Err(BridgeError::validation(format!(
                    "Kode KFA {code} tidak ditemukan di master KFA SATUSEHAT."
                )));
            }
            KfaMapping {
                kfa_code: code,
                name: display_name,
                brand,
                product_type,
                source: "manual".to_owned(),
                updated_at: audit::now_rfc3339(),
            }
        };
        store.kfa_map.insert(key.clone(), mapping.clone());
        let mut updated = 0usize;
        for item in store.records.iter_mut() {
            if obat_key(&item.nama_obat) != key {
                continue;
            }
            let changed = item.satusehat_kfa_code != mapping.kfa_code;
            apply_kfa(item, &mapping);
            if changed {
                item.updated_at = audit::now_rfc3339();
                item.updated_by = user.to_owned();
                if matches!(
                    item.satusehat_sync_status.as_str(),
                    "synced" | "error" | "waiting_kfa"
                ) {
                    item.satusehat_sync_status = "pending".to_owned();
                    item.satusehat_sync_message =
                        "Mapping KFA diisi/diubah — siap sinkron ulang.".to_owned();
                }
                updated += 1;
            }
        }
        self.save(&store)?;
        Ok(json!({ "success": true, "kfa": mapping, "updated": updated }))
    }

    /// Retry MedicationStatement yang sebelumnya gagal karena duplicate (idempotensi cari existing).
    pub async fn retry_duplicate_statements(
        &self,
        limit: usize,
        user: &str,
    ) -> Result<Value, BridgeError> {
        let store = self.load();
        let mut targets: Vec<(u64, u64)> = store
            .records
            .iter()
            .filter(|rec| {
                rec.source == "rm_digital"
                    && rec.satusehat_sync_status == "error"
                    && rec
                        .satusehat_sync_message
                        .to_ascii_lowercase()
                        .contains("duplicate")
            })
            .map(|rec| (rec.id, rec.resume_record_id))
            .collect();
        if limit > 0 && targets.len() > limit {
            targets.truncate(limit);
        }
        let mut synced = 0usize;
        let mut failed = 0usize;
        let mut results = Vec::new();
        for (id, resume_id) in targets {
            match self
                .sync_statements_for_resume(resume_id, &[id], 1, user)
                .await
            {
                Ok(value) => {
                    let ok = value.get("synced").and_then(Value::as_u64).unwrap_or(0) > 0;
                    if ok {
                        synced += 1;
                    } else {
                        failed += 1;
                    }
                    results.push(json!({
                        "id": id,
                        "resume_record_id": resume_id,
                        "action": if ok { "synced" } else { "failed" },
                        "message": value.get("results").cloned().unwrap_or(Value::Null),
                    }));
                }
                Err(error) => {
                    failed += 1;
                    results.push(json!({
                        "id": id,
                        "resume_record_id": resume_id,
                        "action": "error",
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

    /// Kirim pending MedicationStatement RM Digital secara bertahap (dikelompokkan per E-Resume).
    pub async fn sync_pending_statements(
        &self,
        limit: usize,
        user: &str,
    ) -> Result<Value, BridgeError> {
        let store = self.load();
        let mut targets: Vec<(u64, u64)> = store
            .records
            .iter()
            .filter(|rec| {
                rec.source == "rm_digital"
                    && !matches!(
                        rec.satusehat_sync_status.as_str(),
                        "synced" | "waiting_kfa"
                    )
            })
            .map(|rec| (rec.resume_record_id, rec.id))
            .collect();
        targets.sort_by_key(|(resume_id, id)| (*resume_id, *id));
        if limit > 0 && targets.len() > limit {
            targets.truncate(limit);
        }
        let total = targets.len();
        let mut by_resume: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
        for (resume_id, id) in targets {
            by_resume.entry(resume_id).or_default().push(id);
        }
        let mut synced = 0usize;
        let mut failed = 0usize;
        let mut waiting_kfa = 0usize;
        let mut results = Vec::new();
        for (resume_id, ids) in by_resume {
            match self
                .sync_statements_for_resume(resume_id, &ids, 0, user)
                .await
            {
                Ok(value) => {
                    let batch_synced = value
                        .get("synced")
                        .and_then(Value::as_u64)
                        .unwrap_or(0) as usize;
                    let batch_failed = value
                        .get("failed")
                        .and_then(Value::as_u64)
                        .unwrap_or(0) as usize;
                    synced += batch_synced;
                    failed += batch_failed;
                    if let Some(items) = value.get("results").and_then(Value::as_array) {
                        for item in items {
                            let message = item
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            if item.get("action").and_then(Value::as_str) == Some("failed")
                                && message.contains("Kode KFA")
                            {
                                waiting_kfa += 1;
                            }
                            if results.len() < 100 {
                                results.push(json!({
                                    "resume_record_id": resume_id,
                                    "id": item.get("id").cloned().unwrap_or(Value::Null),
                                    "nama_obat": item.get("nama_obat").cloned().unwrap_or(Value::Null),
                                    "action": item.get("action").cloned().unwrap_or(Value::Null),
                                    "message": item.get("message").cloned().unwrap_or(Value::Null),
                                }));
                            }
                        }
                    }
                }
                Err(error) => {
                    failed += ids.len();
                    if results.len() < 100 {
                        results.push(json!({
                            "resume_record_id": resume_id,
                            "action": "error",
                            "message": error.message,
                        }));
                    }
                }
            }
        }
        Ok(json!({
            "success": failed == 0,
            "total": total,
            "synced": synced,
            "failed": failed,
            "waiting_kfa": waiting_kfa,
            "results": results,
        }))
    }

    pub async fn sync_for_resume(
        &self,
        resume_record_id: u64,
        ids: &[u64],
        limit: usize,
        user: &str,
    ) -> Result<Value, BridgeError> {
        let Some(resume) = ResumeService::new().get(resume_record_id) else {
            return Err(BridgeError::not_found(
                "NOT_FOUND",
                "Data E-Resume tidak ditemukan.",
            ));
        };
        let store = self.load();
        let mut targets: Vec<u64> = if !ids.is_empty() {
            ids.to_vec()
        } else {
            store
                .records
                .iter()
                .filter(|rec| {
                    rec.resume_record_id == resume_record_id
                        && (rec.satusehat_sync_status != "synced"
                            || rec.satusehat_medication_request_id.trim().is_empty())
                })
                .map(|rec| rec.id)
                .collect()
        };
        if limit > 0 && targets.len() > limit {
            targets.truncate(limit);
        }
        let config = SatusehatConfig::load();
        let mut kfa_map = store.kfa_map.clone();
        let mut synced = 0usize;
        let mut failed = 0usize;
        let mut results = Vec::new();
        for id in targets {
            let Some(mut record) = store.records.iter().find(|rec| rec.id == id).cloned() else {
                continue;
            };
            let prior_action = if record
                .satusehat_medication_request_id
                .trim()
                .is_empty()
            {
                "POST"
            } else {
                "PUT"
            };
            self.set_sync_state(id, "syncing", "", user)?;
            match sync_drug(&config, &resume, &mut record, &mut kfa_map).await {
                Ok(hit) => {
                    record.satusehat_sync_status = "synced".to_owned();
                    record.satusehat_sync_message = hit.message.clone();
                    record.satusehat_synced_at = audit::now_rfc3339();
                    record.updated_at = audit::now_rfc3339();
                    record.updated_by = user.to_owned();
                    let log = json!({
                        "ts": audit::now_rfc3339(),
                        "action": hit.action,
                        "http_status": hit.http_status,
                        "success": true,
                        "message": hit.message,
                        "medication_id": record.satusehat_medication_id,
                        "medication_request_id": record.satusehat_medication_request_id,
                        "medication_dispense_id": record.satusehat_medication_dispense_id,
                        "user": user,
                    });
                    self.persist(&record, log, &kfa_map)?;
                    synced += 1;
                    results.push(json!({
                        "id": id,
                        "nama_obat": record.nama_obat,
                        "jenis": record.jenis,
                        "action": "synced",
                        "medication_id": record.satusehat_medication_id,
                        "medication_request_id": record.satusehat_medication_request_id,
                        "medication_dispense_id": record.satusehat_medication_dispense_id,
                        "message": record.satusehat_sync_message,
                    }));
                }
                Err((http_status, message)) => {
                    let status = if message.contains("Kode KFA") {
                        "waiting_kfa"
                    } else {
                        "error"
                    };
                    record.satusehat_sync_status = status.to_owned();
                    record.satusehat_sync_message = message.clone();
                    record.updated_at = audit::now_rfc3339();
                    record.updated_by = user.to_owned();
                    let log = json!({
                        "ts": audit::now_rfc3339(),
                        "action": prior_action,
                        "http_status": http_status,
                        "success": false,
                        "status": status,
                        "message": message,
                        "medication_id": record.satusehat_medication_id,
                        "medication_request_id": record.satusehat_medication_request_id,
                        "medication_dispense_id": record.satusehat_medication_dispense_id,
                        "user": user,
                    });
                    self.persist(&record, log, &kfa_map)?;
                    failed += 1;
                    results.push(json!({
                        "id": id,
                        "nama_obat": record.nama_obat,
                        "jenis": record.jenis,
                        "action": "failed",
                        "message": message,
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

    fn persist(
        &self,
        record: &DrugRecord,
        log: Value,
        kfa_map: &BTreeMap<String, KfaMapping>,
    ) -> Result<(), BridgeError> {
        let mut store = self.load();
        store.kfa_map = kfa_map.clone();
        if let Some(item) = store.records.iter_mut().find(|rec| rec.id == record.id) {
            let logs = std::mem::take(&mut item.logs);
            *item = record.clone();
            item.logs = logs;
            item.logs.insert(0, log);
            if item.logs.len() > 50 {
                item.logs.truncate(50);
            }
        }
        apply_kfa_map_to_records(&mut store);
        self.save(&store)
    }
}

struct SyncHit {
    action: String,
    http_status: u16,
    message: String,
}

async fn sync_drug(
    config: &SatusehatConfig,
    resume: &eresume::ResumeRecord,
    record: &mut DrugRecord,
    kfa_map: &mut BTreeMap<String, KfaMapping>,
) -> Result<SyncHit, (u16, String)> {
    if config.org_id.trim().is_empty() {
        return Err((
            0,
            "Organization ID SATUSEHAT belum dikonfigurasi (Pengaturan → SatuSehat).".to_owned(),
        ));
    }
    if config.client_id.trim().is_empty() || config.client_secret.trim().is_empty() {
        return Err((
            0,
            "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi.".to_owned(),
        ));
    }
    let encounter_id = resume.satusehat_encounter_id.trim().to_owned();
    let ihs = resume.satusehat_patient_id.trim().to_owned();
    if encounter_id.is_empty() || ihs.is_empty() {
        return Err((
            0,
            "Encounter/Patient SATUSEHAT E-Resume belum tersedia — sinkronkan E-Resume dulu."
                .to_owned(),
        ));
    }
    let api = SatusehatApi::from_config(config)
        .ok_or((0u16, "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi.".to_owned()))?;
    let token = api.token().await.map_err(|error| (0u16, error.message))?;

    let key = obat_key(&record.nama_obat);
    if record.satusehat_kfa_code.trim().is_empty() {
        let mapping = if let Some(existing) = kfa_map.get(&key).cloned() {
            existing
        } else {
            match resolve_drug_kfa_auto(&token, &record.nama_obat).await {
                Ok(Some(mapping)) => {
                    kfa_map.insert(key.clone(), mapping.clone());
                    mapping
                }
                Ok(None) => {
                    return Err((
                        0,
                        format!(
                            "Kode KFA obat \"{}\" belum bisa ditentukan otomatis; pilih mapping manual.",
                            record.nama_obat.trim()
                        ),
                    ));
                }
                Err(message) => return Err((0, message)),
            }
        };
        apply_kfa(record, &mapping);
    }

    let medication_id = upsert_medication(
        config,
        &token,
        record,
        record.satusehat_medication_id.trim(),
        "POST",
    )
    .await?;
    record.satusehat_medication_id = medication_id.clone();

    let request_payload = build_medication_request(config, resume, record);
    let (request_id, request_status, request_action) = upsert_resource(
        &token,
        "MedicationRequest",
        record.satusehat_medication_request_id.trim(),
        &request_payload,
    )
    .await?;
    record.satusehat_medication_request_id = request_id;

    let dispense_payload = build_medication_dispense(config, resume, record);
    let (dispense_id, dispense_status, dispense_action) = upsert_resource(
        &token,
        "MedicationDispense",
        record.satusehat_medication_dispense_id.trim(),
        &dispense_payload,
    )
    .await?;
    record.satusehat_medication_dispense_id = dispense_id;

    Ok(SyncHit {
        action: format!("{request_action}/{dispense_action}"),
        http_status: dispense_status.or(request_status).unwrap_or(200),
        message: format!(
            "Medication, MedicationRequest & MedicationDispense berhasil {} di SATUSEHAT.",
            if request_action == "POST" { "dibuat" } else { "diperbarui" }
        ),
    })
}

async fn sync_statement(
    config: &SatusehatConfig,
    resume: &eresume::ResumeRecord,
    record: &mut DrugRecord,
    kfa_map: &mut BTreeMap<String, KfaMapping>,
) -> Result<SyncHit, (u16, String)> {
    if config.org_id.trim().is_empty() {
        return Err((
            0,
            "Organization ID SATUSEHAT belum dikonfigurasi (Pengaturan → SatuSehat).".to_owned(),
        ));
    }
    if config.client_id.trim().is_empty() || config.client_secret.trim().is_empty() {
        return Err((
            0,
            "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi.".to_owned(),
        ));
    }
    let encounter_id = resume.satusehat_encounter_id.trim().to_owned();
    let ihs = resume.satusehat_patient_id.trim().to_owned();
    if encounter_id.is_empty() || ihs.is_empty() {
        return Err((
            0,
            "Encounter/Patient SATUSEHAT E-Resume belum tersedia — sinkronkan E-Resume dulu."
                .to_owned(),
        ));
    }
    let api = SatusehatApi::from_config(config)
        .ok_or((0u16, "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi.".to_owned()))?;
    let token = api.token().await.map_err(|error| (0u16, error.message))?;

    let key = obat_key(&record.nama_obat);
    if record.satusehat_kfa_code.trim().is_empty() {
        let mapping = if let Some(existing) = kfa_map.get(&key).cloned() {
            existing
        } else {
            match resolve_drug_kfa_auto(&token, &record.nama_obat).await {
                Ok(Some(mapping)) => {
                    kfa_map.insert(key.clone(), mapping.clone());
                    mapping
                }
                Ok(None) => {
                    return Err((
                        0,
                        format!(
                            "Kode KFA obat \"{}\" belum bisa ditentukan otomatis; pilih mapping manual.",
                            record.nama_obat.trim()
                        ),
                    ));
                }
                Err(message) => return Err((0, message)),
            }
        };
        apply_kfa(record, &mapping);
    }

    let payload = build_medication_statement(config, resume, record);
    let (statement_id, status, action) = match upsert_resource(
        &token,
        "MedicationStatement",
        record.satusehat_medication_statement_id.trim(),
        &payload,
    )
    .await
    {
        Ok(value) => value,
        Err((code, message))
            if record.satusehat_medication_statement_id.trim().is_empty()
                && message.to_ascii_lowercase().contains("duplicate") =>
        {
            if let Some(existing) =
                find_existing_medication_statement(&token, resume, record).await
            {
                record.satusehat_medication_statement_id = existing;
                let retry_payload = build_medication_statement(config, resume, record);
                upsert_resource(
                    &token,
                    "MedicationStatement",
                    record.satusehat_medication_statement_id.trim(),
                    &retry_payload,
                )
                .await?
            } else {
                return Err((code, message));
            }
        }
        Err(error) => return Err(error),
    };
    record.satusehat_medication_statement_id = statement_id;
    Ok(SyncHit {
        action,
        http_status: status.unwrap_or(200),
        message: "MedicationStatement berhasil dikirim ke SATUSEHAT.".to_owned(),
    })
}

async fn upsert_medication(
    config: &SatusehatConfig,
    token: &str,
    record: &DrugRecord,
    existing_id: &str,
    fallback_action: &str,
) -> Result<String, (u16, String)> {
    let action = if existing_id.trim().is_empty() {
        fallback_action
    } else {
        "PUT"
    };
    let payload = build_medication_payload(config, record, action == "PUT");
    let (id, _status, _action) =
        upsert_resource(token, "Medication", existing_id, &payload).await?;
    Ok(id)
}

async fn find_existing_medication_statement(
    token: &str,
    resume: &eresume::ResumeRecord,
    record: &DrugRecord,
) -> Option<String> {
    let ihs = resume.satusehat_patient_id.trim();
    let encounter = format!("Encounter/{}", resume.satusehat_encounter_id.trim());
    if ihs.is_empty() || resume.satusehat_encounter_id.trim().is_empty() {
        return None;
    }
    let expected_when = if record.effective_date.trim().is_empty() {
        occurrence_datetime(&resume.tanggal)
    } else {
        occurrence_datetime(&record.effective_date)
    };
    let expected_date = expected_when.get(0..10).unwrap_or("").to_owned();
    let urls = [
        format!(
            "{SATUSEHAT_BASE}/fhir-r4/v1/MedicationStatement?context={}&_count=100",
            encode(&encounter)
        ),
        format!(
            "{SATUSEHAT_BASE}/fhir-r4/v1/MedicationStatement?subject={}&_count=200",
            encode(&format!("Patient/{ihs}"))
        ),
        format!(
            "{SATUSEHAT_BASE}/fhir-r4/v1/MedicationStatement?patient={}&_count=200",
            encode(&format!("Patient/{ihs}"))
        ),
    ];
    let headers = vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("Accept".to_owned(), "application/json".to_owned()),
    ];
    for url in urls {
        let Ok(response) =
            crate::pacs::ss_http::request("GET", &url, &headers, None, 30).await
        else {
            continue;
        };
        if !(200..300).contains(&response.status) {
            continue;
        }
        let value: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
        let Some(entries) = value.get("entry").and_then(Value::as_array) else {
            continue;
        };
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
            let encounter_match = resource
                .get("context")
                .or_else(|| resource.get("encounter"))
                .and_then(|value| value.get("reference"))
                .and_then(Value::as_str)
                .map(|value| value.trim().eq_ignore_ascii_case(&encounter))
                .unwrap_or(false);
            if !encounter_match {
                continue;
            }
            let med_match = resource
                .get("medicationCodeableConcept")
                .map(|concept| {
                    let code_match = concept
                        .get("coding")
                        .and_then(Value::as_array)
                        .map(|items| {
                            items.iter().any(|coding| {
                                coding
                                    .get("code")
                                    .and_then(Value::as_str)
                                    .map(|code| {
                                        code.trim()
                                            == record.satusehat_kfa_code.trim()
                                            && !code.trim().is_empty()
                                    })
                                    .unwrap_or(false)
                            })
                        })
                        .unwrap_or(false);
                    let text_match = concept
                        .get("text")
                        .and_then(Value::as_str)
                        .map(|text| obat_key(text) == obat_key(&record.nama_obat))
                        .unwrap_or(false);
                    code_match || text_match
                })
                .unwrap_or(false);
            if !med_match {
                continue;
            }
            let date_match = resource
                .get("effectiveDateTime")
                .and_then(Value::as_str)
                .map(|value| expected_date.is_empty() || value.trim().starts_with(&expected_date))
                .unwrap_or(true);
            if date_match {
                return Some(id.to_owned());
            }
        }
    }
    None
}

async fn upsert_resource(
    token: &str,
    resource: &str,
    existing_id: &str,
    payload: &Value,
) -> Result<(String, Option<u16>, String), (u16, String)> {
    let action = if existing_id.trim().is_empty() {
        "POST"
    } else {
        "PUT"
    };
    let body_text = serde_json::to_string(payload)
        .map_err(|error| (0u16, format!("Gagal encode payload {resource}: {error}")))?;
    let url = if action == "POST" {
        format!("{SATUSEHAT_BASE}/fhir-r4/v1/{resource}")
    } else {
        format!(
            "{SATUSEHAT_BASE}/fhir-r4/v1/{resource}/{}",
            encode(existing_id.trim())
        )
    };
    let headers = vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("Accept".to_owned(), "application/json".to_owned()),
        ("Content-Type".to_owned(), "application/json".to_owned()),
    ];
    let response = crate::pacs::ss_http::request(action, &url, &headers, Some(&body_text), 30)
        .await
        .map_err(|error| (0u16, format!("Koneksi ke API SATUSEHAT gagal: {error}")))?;
    let decoded: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
    if !(200..300).contains(&response.status) {
        return Err((
            response.status,
            extract_fhir_error(&decoded, &response.body, response.status),
        ));
    }
    let id = decoded
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| existing_id.trim().to_owned());
    if id.is_empty() {
        return Err((
            response.status,
            format!("Respons SATUSEHAT tidak memuat ID {resource}."),
        ));
    }
    Ok((id, Some(response.status), action.to_owned()))
}

fn build_medication_payload(
    config: &SatusehatConfig,
    record: &DrugRecord,
    include_id: bool,
) -> Value {
    let display = kfa_display(record);
    let org = if config.org_id.trim().is_empty() {
        "organization"
    } else {
        config.org_id.trim()
    };
    let mut payload = json!({
        "resourceType": "Medication",
        "meta": { "profile": [MEDICATION_PROFILE] },
        "identifier": [{
            "system": format!("http://sys-ids.kemkes.go.id/medication/{org}"),
            "value": format!("{}-{}", record.resume_id, record.id)
        }],
        "extension": [{
            "url": "https://fhir.kemkes.go.id/r4/StructureDefinition/MedicationType",
            "valueCodeableConcept": {
                "coding": [{
                    "system": "http://terminology.kemkes.go.id/CodeSystem/medication-type",
                    "code": "NC",
                    "display": "Non-compound"
                }]
            }
        }],
        "code": {
            "coding": [{
                "system": KFA_SYSTEM,
                "code": record.satusehat_kfa_code.trim(),
                "display": display
            }],
            "text": record.nama_obat.trim()
        }
    });
    if include_id && !record.satusehat_medication_id.trim().is_empty() {
        payload["id"] = json!(record.satusehat_medication_id.trim());
    }
    payload
}

fn build_medication_statement(
    config: &SatusehatConfig,
    resume: &eresume::ResumeRecord,
    record: &DrugRecord,
) -> Value {
    let display = kfa_display(record);
    let when = if record.effective_date.trim().is_empty() {
        occurrence_datetime(&resume.tanggal)
    } else {
        occurrence_datetime(&record.effective_date)
    };
    let mut payload = json!({
        "resourceType": "MedicationStatement",
        "meta": {
            "profile": [MEDICATION_STATEMENT_PROFILE],
            "tag": [{
                "system": "http://sys-ids.kemkes.go.id/organization",
                "code": config.org_id.trim()
            }]
        },
        "status": "completed",
        "medicationCodeableConcept": {
            "coding": [{
                "system": KFA_SYSTEM,
                "code": record.satusehat_kfa_code.trim(),
                "display": display
            }],
            "text": record.nama_obat.trim()
        },
        "subject": {
            "reference": format!("Patient/{}", resume.satusehat_patient_id.trim()),
            "display": resume.nama.trim()
        },
        "context": {
            "reference": format!("Encounter/{}", resume.satusehat_encounter_id.trim())
        },
        "effectiveDateTime": when,
        "dateAsserted": when
    });
    if !resume.satusehat_practitioner_id.trim().is_empty() {
        payload["informationSource"] = json!({
            "reference": format!("Practitioner/{}", resume.satusehat_practitioner_id.trim()),
            "display": resume.dpjp.trim()
        });
    }
    let dosage = dosage_text(record);
    if !dosage.is_empty() {
        payload["dosage"] = json!([{ "text": dosage }]);
    }
    if !record.satusehat_medication_statement_id.trim().is_empty() {
        payload["id"] = json!(record.satusehat_medication_statement_id.trim());
    }
    if config.org_id.trim().is_empty() {
        payload["meta"].as_object_mut().map(|meta| meta.remove("tag"));
    }
    payload
}

fn build_medication_request(
    config: &SatusehatConfig,
    resume: &eresume::ResumeRecord,
    record: &DrugRecord,
) -> Value {
    let display = kfa_display(record);
    let mut medication = json!({
        "medicationCodeableConcept": {
            "coding": [{
                "system": KFA_SYSTEM,
                "code": record.satusehat_kfa_code.trim(),
                "display": display
            }],
            "text": record.nama_obat.trim()
        }
    });
    if !record.satusehat_medication_id.trim().is_empty() {
        medication = json!({
            "medicationReference": {
                "reference": format!("Medication/{}", record.satusehat_medication_id.trim()),
                "display": display
            }
        });
    }
    let mut payload = json!({
        "resourceType": "MedicationRequest",
        "meta": { "profile": [MEDICATION_REQUEST_PROFILE] },
        "identifier": resource_identifier(config, "prescription", record),
        "status": "active",
        "intent": "order",
        "subject": {
            "reference": format!("Patient/{}", resume.satusehat_patient_id.trim()),
            "display": resume.nama.trim()
        },
        "encounter": {
            "reference": format!("Encounter/{}", resume.satusehat_encounter_id.trim())
        },
        "authoredOn": occurrence_datetime(&resume.tanggal),
        "requester": {
            "reference": format!("Practitioner/{}", resume.satusehat_practitioner_id.trim()),
            "display": resume.dpjp.trim()
        },
        "substitution": { "allowedBoolean": true }
    });
    if let Some(obj) = payload.as_object_mut() {
        if let Some(med) = medication.as_object() {
            for (key, value) in med {
                obj.insert(key.clone(), value.clone());
            }
        }
    }
    let dosage = dosage_text(record);
    if !dosage.is_empty() {
        payload["dosageInstruction"] = json!([{ "text": dosage }]);
    }
    if !record.satusehat_medication_request_id.trim().is_empty() {
        payload["id"] = json!(record.satusehat_medication_request_id.trim());
    }
    if !config.org_id.trim().is_empty() {
        payload["meta"]["tag"] = json!([{
            "system": "http://sys-ids.kemkes.go.id/organization",
            "code": config.org_id.trim()
        }]);
    }
    payload
}

fn build_medication_dispense(
    config: &SatusehatConfig,
    resume: &eresume::ResumeRecord,
    record: &DrugRecord,
) -> Value {
    let display = kfa_display(record);
    let mut payload = json!({
        "resourceType": "MedicationDispense",
        "meta": { "profile": [MEDICATION_DISPENSE_PROFILE] },
        "identifier": resource_identifier(config, "prescription", record),
        "status": "completed",
        "subject": {
            "reference": format!("Patient/{}", resume.satusehat_patient_id.trim()),
            "display": resume.nama.trim()
        },
        "context": {
            "reference": format!("Encounter/{}", resume.satusehat_encounter_id.trim())
        },
        "performer": [{
            "actor": {
                "reference": format!("Practitioner/{}", resume.satusehat_practitioner_id.trim()),
                "display": resume.dpjp.trim()
            }
        }],
        "whenHandedOver": occurrence_datetime(&resume.tanggal),
        "substitution": { "wasSubstituted": false }
    });
    if !record.satusehat_medication_id.trim().is_empty() {
        payload["medicationReference"] = json!({
            "reference": format!("Medication/{}", record.satusehat_medication_id.trim()),
            "display": display
        });
    } else {
        payload["medicationCodeableConcept"] = json!({
            "coding": [{
                "system": KFA_SYSTEM,
                "code": record.satusehat_kfa_code.trim(),
                "display": display
            }],
            "text": record.nama_obat.trim()
        });
    }
    if !record.satusehat_medication_request_id.trim().is_empty() {
        payload["authorizingPrescription"] = json!([{
            "reference": format!(
                "MedicationRequest/{}",
                record.satusehat_medication_request_id.trim()
            )
        }]);
    }
    let dosage = dosage_text(record);
    if !dosage.is_empty() {
        payload["dosageInstruction"] = json!([{ "text": dosage }]);
    }
    if !record.satusehat_medication_dispense_id.trim().is_empty() {
        payload["id"] = json!(record.satusehat_medication_dispense_id.trim());
    }
    if !config.org_id.trim().is_empty() {
        payload["meta"]["tag"] = json!([{
            "system": "http://sys-ids.kemkes.go.id/organization",
            "code": config.org_id.trim()
        }]);
    }
    payload
}

fn resource_identifier(
    config: &SatusehatConfig,
    kind: &str,
    record: &DrugRecord,
) -> Value {
    let org = if config.org_id.trim().is_empty() {
        "organization"
    } else {
        config.org_id.trim()
    };
    json!([{
        "system": format!("http://sys-ids.kemkes.go.id/{kind}/{org}"),
        "value": format!("{}-{}", record.resume_id, record.id)
    }])
}

fn kfa_display(record: &DrugRecord) -> String {
    if !record.satusehat_kfa_brand.trim().is_empty() {
        record.satusehat_kfa_brand.trim().to_owned()
    } else if !record.satusehat_kfa_name.trim().is_empty() {
        record.satusehat_kfa_name.trim().to_owned()
    } else {
        record.nama_obat.trim().to_owned()
    }
}

fn dosage_text(record: &DrugRecord) -> String {
    [
        record.dosis.trim(),
        record.frekuensi.trim(),
        record.cara_pemberian.trim(),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(", ")
}

fn occurrence_datetime(tanggal: &str) -> String {
    let ymd = eresume::normalize_ymd(tanggal);
    if ymd.is_empty() {
        audit::now_rfc3339()
    } else {
        format!("{ymd}T00:00:00+07:00")
    }
}

fn apply_row(
    record: &mut DrugRecord,
    resume: &eresume::ResumeRecord,
    row: &satusehat::SimrsDrugRow,
) -> bool {
    let mut changed = false;
    let mut assign = |target: &mut String, value: &str| {
        if target != value {
            *target = value.to_owned();
            changed = true;
        }
    };
    assign(&mut record.resume_id, &resume.resume_id);
    assign(&mut record.regno, &resume.regno);
    assign(&mut record.rm, &resume.rm);
    assign(&mut record.pasien, &resume.nama);
    assign(&mut record.dokter, &resume.dpjp);
    assign(&mut record.tanggal, &resume.tanggal);
    assign(&mut record.jenis, &row.jenis);
    assign(&mut record.nama_obat, &row.nama);
    assign(&mut record.jumlah, &row.jumlah);
    assign(&mut record.dosis, &row.dosis);
    assign(&mut record.frekuensi, &row.frekuensi);
    assign(&mut record.cara_pemberian, &row.cara_pemberian);
    changed
}

fn accumulate_med_fetch(
    resume_id: u64,
    label: &str,
    result: &Value,
    fetched: &mut u64,
    inserted: &mut u64,
    updated: &mut u64,
    items: &mut Vec<Value>,
) {
    let num = |key: &str| result.get(key).and_then(Value::as_u64).unwrap_or(0);
    let f = num("fetched");
    let i = num("inserted");
    let u = num("updated");
    *fetched += f;
    *inserted += i;
    *updated += u;
    items.push(json!({
        "resume_record_id": resume_id,
        "source": label,
        "fetched": f,
        "inserted": i,
        "updated": u,
    }));
}

fn apply_rm_row(
    record: &mut DrugRecord,
    resume: &eresume::ResumeRecord,
    row: &satusehat::SimrsRmDrugRow,
) -> bool {
    let mut changed = false;
    let mut assign = |target: &mut String, value: &str| {
        if target != value {
            *target = value.to_owned();
            changed = true;
        }
    };
    assign(&mut record.resume_id, &resume.resume_id);
    assign(&mut record.regno, &resume.regno);
    assign(&mut record.rm, &resume.rm);
    assign(&mut record.pasien, &resume.nama);
    let dokter = if row.dokter.trim().is_empty() {
        resume.dpjp.as_str()
    } else {
        row.dokter.trim()
    };
    assign(&mut record.dokter, dokter);
    assign(&mut record.tanggal, &resume.tanggal);
    assign(&mut record.effective_date, &row.tanggal);
    assign(&mut record.jenis, "rm_digital");
    assign(&mut record.source, "rm_digital");
    assign(&mut record.nota, &row.nota);
    assign(&mut record.nama_obat, &row.obat);
    assign(&mut record.jumlah, &row.qty);
    assign(&mut record.dosis, &row.dosis);
    assign(&mut record.frekuensi, "");
    assign(&mut record.cara_pemberian, "");
    changed
}

fn apply_kfa(record: &mut DrugRecord, mapping: &KfaMapping) {
    record.satusehat_kfa_code = mapping.kfa_code.clone();
    record.satusehat_kfa_name = mapping.name.clone();
    record.satusehat_kfa_brand = mapping.brand.clone();
    record.satusehat_kfa_type = mapping.product_type.clone();
    record.satusehat_kfa_source = mapping.source.clone();
}

fn apply_kfa_map_to_records(store: &mut DrugStore) {
    for record in &mut store.records {
        if record.satusehat_kfa_code.trim().is_empty() {
            if let Some(mapping) = store.kfa_map.get(&obat_key(&record.nama_obat)) {
                apply_kfa(record, mapping);
            }
        }
    }
}

fn obat_key(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase()
}

fn record_value(rec: &DrugRecord) -> Value {
    let sync_status = if rec.satusehat_sync_status.trim().is_empty() {
        "pending"
    } else {
        rec.satusehat_sync_status.as_str()
    };
    json!({
        "id": rec.id,
        "resume_record_id": rec.resume_record_id,
        "resume_id": rec.resume_id,
        "regno": rec.regno,
        "rm": rec.rm,
        "pasien": rec.pasien,
        "dokter": rec.dokter,
        "tanggal": rec.tanggal,
        "effective_date": rec.effective_date,
        "jenis": rec.jenis,
        "source": rec.source,
        "nota": rec.nota,
        "nama_obat": rec.nama_obat,
        "jumlah": rec.jumlah,
        "dosis": rec.dosis,
        "frekuensi": rec.frekuensi,
        "cara_pemberian": rec.cara_pemberian,
        "satusehat_medication_id": rec.satusehat_medication_id,
        "satusehat_medication_request_id": rec.satusehat_medication_request_id,
        "satusehat_medication_dispense_id": rec.satusehat_medication_dispense_id,
        "satusehat_medication_statement_id": rec.satusehat_medication_statement_id,
        "satusehat_kfa_code": rec.satusehat_kfa_code,
        "satusehat_kfa_name": rec.satusehat_kfa_name,
        "satusehat_kfa_brand": rec.satusehat_kfa_brand,
        "satusehat_kfa_type": rec.satusehat_kfa_type,
        "satusehat_kfa_source": rec.satusehat_kfa_source,
        "has_kfa": !rec.satusehat_kfa_code.trim().is_empty(),
        "satusehat_sync_status": sync_status,
        "satusehat_sync_status_label": sync_label(sync_status),
        "satusehat_sync_message": rec.satusehat_sync_message,
        "satusehat_synced_at": rec.satusehat_synced_at,
    })
}

fn sync_label(value: &str) -> String {
    match value {
        "synced" => "Terkirim",
        "error" => "Gagal",
        "syncing" => "Menyinkronkan",
        "waiting_kfa" => "Menunggu KFA",
        "pending" => "Belum Sinkron",
        _ => value,
    }
    .to_owned()
}

async fn resolve_drug_kfa_auto(token: &str, name: &str) -> Result<Option<KfaMapping>, String> {
    if let Some(mapping) = resolve_drug_kfa_local_from_default(name) {
        return Ok(Some(mapping));
    }
    let keyword = drug_search_keyword(name);
    if keyword.trim().is_empty() {
        return Ok(None);
    }
    let candidates = immunization::kfa_search(token, &keyword, 20).await?;
    if let Some(candidate) = pick_best_drug_kfa(name, &keyword, &candidates) {
        return Ok(Some(kfa_mapping_from_candidate(candidate, "auto")));
    }
    let fallback = drug_search_fallback_keyword(name);
    if !fallback.trim().is_empty() && fallback != keyword {
        if let Ok(more) = immunization::kfa_search(token, &fallback, 20).await {
            if let Some(candidate) = pick_best_drug_kfa(name, &fallback, &more) {
                return Ok(Some(kfa_mapping_from_candidate(candidate, "auto")));
            }
        }
    }
    Ok(None)
}

fn resolve_drug_kfa_local_from_default(name: &str) -> Option<KfaMapping> {
    let master = KfaMasterService::new().load()?;
    resolve_drug_kfa_local(&master, name)
}

fn manual_drug_kfa_code(name: &str) -> Option<&'static str> {
    let up = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase();
    let code = match up.as_str() {
        "CITICHOLINE TAB, 500 MG" => "93016803",
        "CITICHOLINE INJ, 500 MG / 4 ML" => "93016802",
        "CEFAZOLINE INJ, 1 GR" => "93016586",
        "VIP ALBUMIN CAPS" => "93025013",
        "PK CRYSTAL / KALIUM PERMANGANAT POT 5 GR" => "93017197",
        "MAXBIOTIX SACHET" => "93026322",
        "ATS 1.500 UI INJ (BIOSAT 1,5)*" => "93014730",
        "VAKSIN HB UNIJECT ANAK (HBO) # DINKES #" => "93020884",
        "VAKSIN POLIO / 10 DOSIS # DINKES #" => "93004980",
        "DUTASTERIDE TAB, 0.5 MG" => "93016037",
        _ => return None,
    };
    Some(code)
}

fn resolve_drug_kfa_local(master: &KfaMasterStore, name: &str) -> Option<KfaMapping> {
    let service = KfaMasterService::new();
    if let Some(code) = manual_drug_kfa_code(name) {
        if let Some(candidate) = master
            .items
            .iter()
            .find(|item| item.kfa_code == code)
        {
            return Some(kfa_mapping_from_candidate(candidate, "manual"));
        }
    }
    let keyword = drug_search_keyword(name);
    if !keyword.trim().is_empty() {
        let candidates = service.search(master, &keyword, 300);
        if let Some(candidate) = pick_best_drug_kfa(name, &keyword, &candidates) {
            return Some(kfa_mapping_from_candidate(candidate, "kfa_master"));
        }
    }
    let fallback = drug_search_fallback_keyword(name);
    if !fallback.trim().is_empty() && fallback != keyword {
        let candidates = service.search(master, &fallback, 300);
        if let Some(candidate) = pick_best_drug_kfa(name, &fallback, &candidates) {
            return Some(kfa_mapping_from_candidate(candidate, "kfa_master"));
        }
    }
    None
}

fn kfa_mapping_from_candidate(candidate: &KfaCandidate, source: &str) -> KfaMapping {
    KfaMapping {
        kfa_code: candidate.kfa_code.clone(),
        name: candidate.name.clone(),
        brand: candidate.brand.clone(),
        product_type: candidate.product_type.clone(),
        source: source.to_owned(),
        updated_at: audit::now_rfc3339(),
    }
}

/// Keyword cadangan bila keyword lengkap (dosis/volume) tidak menemukan kandidat KFA.
fn drug_search_fallback_keyword(name: &str) -> String {
    let up = name.trim().to_uppercase();
    let head = up.split(',').next().unwrap_or(up.as_str());
    let cleaned: String = head
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { ' ' })
        .collect();
    let mut out = Vec::new();
    for token in cleaned.split_whitespace() {
        let mapped = match token {
            "TAB" | "TABLET" => "tablet",
            "INJ" | "INJEKSI" | "INJECTION" => "injeksi",
            "INFUS" => "infus",
            "KAP" | "KAPSUL" | "CAP" | "CAPSULE" => "kapsul",
            "SYR" | "SYRUP" | "SIRUP" => "sirup",
            "TETES" | "DROP" | "DROPS" => "tetes",
            "HIGH" | "ALERT" | "AMP" | "AMPUL" | "VIAL" => continue,
            other => other,
        };
        out.push(mapped.to_lowercase());
    }
    out.join(" ")
}

fn drug_search_keyword(name: &str) -> String {
    let up = name.trim().to_uppercase();
    if up.contains("KSR 600") {
        return "potassium chloride 600 mg tablet".to_owned();
    }
    if up.contains("RINGER LACTATE") {
        return "ringer lactate 500 ml satoria".to_owned();
    }
    if up.contains("EZ RAPID") {
        return "ez rapid insulin aspart 300".to_owned();
    }
    if up.contains("INSULIN GLARGINE") {
        return "insulin glargine 300 iu".to_owned();
    }
    if up.contains("METAMIZOLE") {
        return "metamizole 1000 mg injection".to_owned();
    }
    let cleaned: String = up
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { ' ' })
        .collect();
    let mut out: Vec<String> = Vec::new();
    for token in cleaned.split_whitespace() {
        let mapped = match token {
            "TAB" | "TABLET" => "tablet",
            "INJ" | "INJEKSI" | "INJECTION" => "injeksi",
            "INFUS" => "infus",
            "GR" | "G" => "g",
            "IU" | "UI" => "iu",
            "ML" => "ml",
            "MG" => "mg",
            "MCG" => "mcg",
            "AMP" | "AMPUL" | "HIGH" | "ALERT" | "PRE" | "FILLED" | "SYRINGE" | "DOSIS"
            | "DS" => continue,
            _ => token,
        };
        out.push(mapped.to_lowercase());
    }
    out.join(" ")
}

fn pick_best_drug_kfa<'a>(
    name: &str,
    keyword: &str,
    candidates: &'a [KfaCandidate],
) -> Option<&'a KfaCandidate> {
    let up = name.trim().to_uppercase();
    let keyword_tokens: Vec<String> = keyword
        .to_uppercase()
        .split_whitespace()
        .filter(|token| token.len() > 1)
        .map(str::to_owned)
        .collect();
    let main_token = keyword_tokens
        .iter()
        .find(|token| token.len() > 2)
        .cloned()
        .unwrap_or_default();
    let source_form = if up.contains("TAB") || up.contains("TABLET") {
        "tablet"
    } else if up.contains("INJ") || up.contains("INJEKSI") {
        "injeksi"
    } else if up.contains("INFUS") {
        "infus"
    } else if up.contains("SYRUP") || up.contains("SIRUP") {
        "sirup"
    } else if up.contains("KAPSUL") || up.contains(" CAP ") || up.ends_with(" CAP") {
        "kapsul"
    } else if up.contains("DROPS") || up.contains("TETES") {
        "tetes"
    } else {
        ""
    };
    let mut best: Option<(&KfaCandidate, i32)> = None;
    for candidate in candidates {
        let type_name = candidate.product_type.to_uppercase();
        if !type_name.contains("OBAT") || type_name.contains("BAHAN ALAM") {
            continue;
        }
        let brand = candidate.brand.to_uppercase();
        let dosage_form = candidate.dosage_form.to_uppercase();
        let full = format!(
            "{} {} {} {} {}",
            brand,
            candidate.name.to_uppercase(),
            dosage_form,
            candidate.manufacturer.to_uppercase(),
            type_name
        );
        if !main_token.is_empty() && !full.contains(main_token.as_str()) {
            continue;
        }
        let mut score = 5;
        let mut hits = 0;
        for token in &keyword_tokens {
            if full.contains(token.as_str()) {
                score += 10;
                hits += 1;
            }
        }
        if hits == 0 {
            continue;
        }
        let brand_tokens: Vec<&str> = brand
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .filter(|token| {
                token.len() > 1
                    && !matches!(
                        *token,
                        "TABLET" | "INJEKSI" | "INFUS" | "SIRUP" | "KAPSUL" | "OBAT" | "MG" | "ML"
                    )
            })
            .collect();
        for token in brand_tokens {
            if up.contains(token) {
                score += 12;
            }
        }
        for pair in keyword_tokens.windows(2) {
            if pair[0].chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false)
                && !pair[1].chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false)
            {
                let phrase = format!("{} {}", pair[0], pair[1]).to_uppercase();
                if full.contains(&phrase) {
                    score += 28;
                }
            }
        }
        match source_form {
            "tablet" => {
                if full.contains("TABLET") {
                    score += 20;
                }
                if full.contains("ODT")
                    || full.contains("ORODISPERSIBLE")
                    || full.contains("CEPAT LARUT")
                    || full.contains("DISINTEGRASI")
                    || full.contains("ORAL DISSOLVING")
                {
                    score -= 35;
                }
                if full.contains("KAPSUL")
                    || full.contains("SIRUP")
                    || full.contains("INJEKSI")
                    || full.contains("INFUS")
                    || full.contains("TETES")
                {
                    score -= 25;
                }
            }
            "injeksi" => {
                if full.contains("INJEKSI")
                    || full.contains("INJECTION")
                    || full.contains("SERBUK")
                    || full.contains("LARUTAN")
                    || full.contains("CAIRAN")
                {
                    score += 20;
                }
                if full.contains("TABLET") || full.contains("KAPSUL") || full.contains("SIRUP") {
                    score -= 25;
                }
            }
            "infus" => {
                if full.contains("INFUS") {
                    score += 20;
                } else {
                    score -= 25;
                }
            }
            "sirup" => {
                if full.contains("SIRUP") || full.contains("SYRUP") {
                    score += 20;
                } else {
                    score -= 20;
                }
            }
            _ => {}
        }
        if up.contains("SATORIA") && full.contains("SATORIA") {
            score += 35;
        }
        if up.contains("EZ RAPID") && full.contains("EZ RAPID") {
            score += 30;
        }
        if best.map(|(_, current)| score > current).unwrap_or(true) {
            best = Some((candidate, score));
        }
    }
    let (candidate, score) = best?;
    if score < 24 {
        None
    } else {
        Some(candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_drug_search_keywords() {
        assert_eq!(
            drug_search_keyword("PARACETAMOL TAB, 500 MG "),
            "paracetamol tablet 500 mg"
        );
        assert_eq!(
            drug_search_keyword("RANITIDINE INJ, 50 MG / 2 ML"),
            "ranitidine injeksi 50 mg 2 ml"
        );
        assert_eq!(
            drug_search_keyword("RINGER LACTATE 500 ML SATORIA"),
            "ringer lactate 500 ml satoria"
        );
    }

    #[test]
    fn picks_tablet_ondansetron_over_odt() {
        let candidates = vec![
            KfaCandidate {
                kfa_code: "93009916".to_owned(),
                name: "Ondansetron 4 mg Tablet Cepat Larut (ONDANE-4)".to_owned(),
                brand: "ONDANE- 4".to_owned(),
                product_type: "Obat".to_owned(),
                dosage_form: "Tablet Disintegrasi Oral".to_owned(),
                ..KfaCandidate::default()
            },
            KfaCandidate {
                kfa_code: "93021597".to_owned(),
                name: "Ondansetron Hydrochloride 4 mg Tablet Salut Selaput".to_owned(),
                brand: "Ondansetron Hydrochloride 4 mg Tablet Salut Selaput".to_owned(),
                product_type: "Obat".to_owned(),
                dosage_form: "Tablet Salut Selaput".to_owned(),
                ..KfaCandidate::default()
            },
        ];
        let chosen = pick_best_drug_kfa(
            "ONDANsetron TAB, 4 MG",
            "ondansetron tablet 4 mg",
            &candidates,
        )
        .expect("kandidat ondansetron");
        assert_eq!(chosen.kfa_code, "93021597");
    }

    #[test]
    fn builds_medication_resources_with_kfa() {
        let config = SatusehatConfig {
            org_id: "100149111".to_owned(),
            ..SatusehatConfig::default()
        };
        let resume = eresume::ResumeRecord {
            regno: "A261111104".to_owned(),
            rm: "A052159".to_owned(),
            nama: "SAIMA BINTI SABDA".to_owned(),
            dpjp: "dr. Yuliana Kumalasari H, Sp.PD".to_owned(),
            tanggal: "2026-12-01".to_owned(),
            satusehat_patient_id: "P00378140795".to_owned(),
            satusehat_encounter_id: "65e952b9-ca24-499a-8806-4c9e50bc6321".to_owned(),
            satusehat_practitioner_id: "10011897127".to_owned(),
            ..eresume::ResumeRecord::default()
        };
        let record = DrugRecord {
            id: 1,
            resume_record_id: 27,
            nama_obat: "PARACETAMOL TAB, 500 MG".to_owned(),
            jumlah: "10".to_owned(),
            dosis: "1 TABLET".to_owned(),
            frekuensi: "3 X 1 TABLET".to_owned(),
            cara_pemberian: "DIMINUM SESUDAH MAKAN".to_owned(),
            satusehat_kfa_code: "93014001".to_owned(),
            satusehat_kfa_name: "Paracetamol 500 mg Tablet".to_owned(),
            satusehat_kfa_brand: "PARACETAMOL TABLET 500 MG".to_owned(),
            satusehat_medication_id: "med-1".to_owned(),
            ..DrugRecord::default()
        };
        let med = build_medication_payload(&config, &record, false);
        assert_eq!(med["resourceType"], "Medication");
        assert_eq!(med["code"]["coding"][0]["code"], "93014001");
        let req = build_medication_request(&config, &resume, &record);
        assert_eq!(req["resourceType"], "MedicationRequest");
        assert_eq!(req["medicationReference"]["reference"], "Medication/med-1");
        assert_eq!(req["subject"]["reference"], "Patient/P00378140795");
        let disp = build_medication_dispense(&config, &resume, &record);
        assert_eq!(disp["resourceType"], "MedicationDispense");
        assert_eq!(disp["performer"][0]["actor"]["reference"], "Practitioner/10011897127");
        assert_eq!(disp["identifier"][0]["system"], "http://sys-ids.kemkes.go.id/prescription/100149111");
    }

    #[test]
    fn builds_medication_statement_from_rm_digital_row() {
        let config = SatusehatConfig {
            org_id: "100149111".to_owned(),
            ..SatusehatConfig::default()
        };
        let resume = eresume::ResumeRecord {
            nama: "SAIMA BINTI SABDA".to_owned(),
            dpjp: "dr. Yuliana Kumalasari H, Sp.PD".to_owned(),
            tanggal: "2026-12-01".to_owned(),
            satusehat_patient_id: "P00378140795".to_owned(),
            satusehat_encounter_id: "65e952b9-ca24-499a-8806-4c9e50bc6321".to_owned(),
            satusehat_practitioner_id: "10011897127".to_owned(),
            ..eresume::ResumeRecord::default()
        };
        let record = DrugRecord {
            id: 13,
            source: "rm_digital".to_owned(),
            effective_date: "2026-11-28".to_owned(),
            nama_obat: "PARACETAMOL TAB, 500 MG".to_owned(),
            dosis: "1 X 2 TABLET".to_owned(),
            satusehat_kfa_code: "93014001".to_owned(),
            satusehat_kfa_brand: "PARACETAMOL TABLET 500 MG".to_owned(),
            satusehat_medication_statement_id: "stmt-1".to_owned(),
            ..DrugRecord::default()
        };
        let statement = build_medication_statement(&config, &resume, &record);
        assert_eq!(statement["resourceType"], "MedicationStatement");
        assert_eq!(statement["status"], "completed");
        assert_eq!(statement["medicationCodeableConcept"]["coding"][0]["code"], "93014001");
        assert_eq!(statement["subject"]["reference"], "Patient/P00378140795");
        assert_eq!(statement["context"]["reference"], "Encounter/65e952b9-ca24-499a-8806-4c9e50bc6321");
        assert_eq!(statement["effectiveDateTime"], "2026-11-28T00:00:00+07:00");
        assert_eq!(statement["dateAsserted"], "2026-11-28T00:00:00+07:00");
        assert_eq!(statement["informationSource"]["reference"], "Practitioner/10011897127");
        assert_eq!(statement["dosage"][0]["text"], "1 X 2 TABLET");
        assert_eq!(statement["id"], "stmt-1");
    }

    #[test]
    fn matches_drug_name_against_local_kfa_master() {
        let store = KfaMasterStore {
            total: 2,
            items: vec![
                KfaCandidate {
                    kfa_code: "93001928".to_owned(),
                    name: "Ondansetron Hydrochloride 4 mg/2 mL Injeksi".to_owned(),
                    brand: "INVOMIT 4".to_owned(),
                    product_type: "Obat".to_owned(),
                    dosage_form: "Larutan Injeksi".to_owned(),
                    ..KfaCandidate::default()
                },
                KfaCandidate {
                    kfa_code: "93014001".to_owned(),
                    name: "Paracetamol 500 mg Tablet".to_owned(),
                    brand: "PARACETAMOL TABLET 500 MG".to_owned(),
                    product_type: "Obat".to_owned(),
                    dosage_form: "Tablet".to_owned(),
                    ..KfaCandidate::default()
                },
            ],
            ..KfaMasterStore::default()
        };
        let mapping = resolve_drug_kfa_local(&store, "ONDANsetron INJ, 4 MG / 2 ML")
            .expect("mapping lokal ondansetron");
        assert_eq!(mapping.kfa_code, "93001928");
        assert_eq!(mapping.source, "kfa_master");
        assert!(resolve_drug_kfa_local(&store, "OBAT TIDAK ADA 10 MG").is_none());
    }
}
