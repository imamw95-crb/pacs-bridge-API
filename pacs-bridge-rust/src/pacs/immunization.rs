use std::collections::{BTreeMap, HashSet};
use std::io::Cursor;
use std::path::PathBuf;

use calamine::{Data, Reader, open_workbook_auto_from_rs};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::pacs::audit;
use crate::pacs::encounter;
use crate::pacs::eresume::{find_practitioner, normalize_ymd};
use crate::pacs::patient_resolver;
use crate::pacs::error::BridgeError;
use crate::pacs::orthanc::encode;
use crate::pacs::paths;
use crate::pacs::prognas::extract_fhir_error;
use crate::pacs::satusehat::{self, SatusehatApi, SatusehatConfig};

const SATUSEHAT_BASE: &str = "https://api-satusehat.kemkes.go.id";
const KFA_SEARCH_URL: &str = "https://api-satusehat.kemkes.go.id/kfa-v2/products/all";
const KFA_SYSTEM: &str = "http://sys-ids.kemkes.go.id/kfa";
const IMMUNIZATION_PROFILE: &str =
    "https://fhir.kemkes.go.id/r4/StructureDefinition/Immunization";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct KfaCandidate {
    #[serde(default)]
    pub kfa_code: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub brand: String,
    #[serde(default)]
    pub manufacturer: String,
    #[serde(default)]
    pub product_type: String,
    #[serde(default)]
    pub dosage_form: String,
    #[serde(default)]
    pub uom: String,
}

impl KfaCandidate {
    pub(crate) fn from_value(item: &Value) -> Option<Self> {
        let text = |key: &str| -> String {
            item.get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned()
        };
        let kfa_code = text("kfa_code");
        if kfa_code.is_empty() {
            return None;
        }
        let nested = |field: &str| -> String {
            item.get(field)
                .and_then(|value| value.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned()
        };
        Some(Self {
            kfa_code,
            name: text("name"),
            brand: text("nama_dagang"),
            manufacturer: text("manufacturer"),
            product_type: nested("farmalkes_type"),
            dosage_form: nested("dosage_form"),
            uom: nested("uom"),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct KfaMapping {
    #[serde(default)]
    pub kfa_code: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub brand: String,
    #[serde(default)]
    pub product_type: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ImmunizationRecord {
    pub id: u64,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub regno: String,
    #[serde(default)]
    pub rm: String,
    #[serde(default)]
    pub nota: String,
    #[serde(default)]
    pub tanggal: String,
    #[serde(default)]
    pub pasien: String,
    #[serde(default)]
    pub tgl_lahir: String,
    #[serde(default)]
    pub alamat: String,
    #[serde(default)]
    pub obat: String,
    #[serde(default)]
    pub kelompok: String,
    #[serde(default)]
    pub jumlah: String,
    #[serde(default)]
    pub dokter: String,
    #[serde(default)]
    pub unit_asal: String,
    #[serde(default)]
    pub penanggung: String,
    #[serde(default)]
    pub satusehat_immunization_id: String,
    #[serde(default)]
    pub satusehat_immunization_status: String,
    #[serde(default)]
    pub satusehat_patient_id: String,
    #[serde(default)]
    pub satusehat_encounter_id: String,
    #[serde(default)]
    pub satusehat_practitioner_id: String,
    #[serde(default)]
    pub lot_number: String,
    #[serde(default)]
    pub expiration_date: String,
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
struct ImmunizationStore {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    records: Vec<ImmunizationRecord>,
    #[serde(default)]
    kfa_map: BTreeMap<String, KfaMapping>,
}

#[derive(Debug, Clone, Default)]
pub struct ImmunizationFilter {
    pub tgl_awal: String,
    pub tgl_akhir: String,
    pub status_sync: String,
    pub kfa_status: String,
    pub search: String,
}

#[derive(Debug, Clone, Default)]
struct VaccineRow {
    key: String,
    regno: String,
    rm: String,
    nota: String,
    tanggal: String,
    pasien: String,
    tgl_lahir: String,
    alamat: String,
    obat: String,
    kelompok: String,
    jumlah: String,
    dokter: String,
    unit_asal: String,
    penanggung: String,
}

pub struct ImmunizationService {
    path: PathBuf,
}

impl Default for ImmunizationService {
    fn default() -> Self {
        Self::new()
    }
}

impl ImmunizationService {
    pub fn new() -> Self {
        Self {
            path: paths::immunization_file(),
        }
    }

    fn load(&self) -> ImmunizationStore {
        let Ok(raw) = std::fs::read_to_string(&self.path) else {
            return ImmunizationStore::default();
        };
        serde_json::from_str::<ImmunizationStore>(&raw).unwrap_or_default()
    }

    fn save(&self, store: &ImmunizationStore) -> Result<(), BridgeError> {
        paths::ensure_parent(&self.path);
        let json = serde_json::to_string_pretty(store).map_err(|error| {
            BridgeError::internal(format!("Gagal encode data Immunization: {error}"))
        })?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, format!("{json}\n")).map_err(|_| {
            BridgeError::internal("Tidak bisa menulis data Immunization (cek izin folder data/)")
        })?;
        if std::fs::rename(&tmp, &self.path).is_err() {
            let _ = std::fs::remove_file(&self.path);
            std::fs::rename(&tmp, &self.path).map_err(|_| {
                BridgeError::internal("Tidak bisa menyimpan data Immunization")
            })?;
        }
        Ok(())
    }

    pub fn list(&self, filter: &ImmunizationFilter) -> Vec<Value> {
        let store = self.load();
        let search = filter.search.trim().to_lowercase();
        let status_map = match filter.status_sync.trim().to_lowercase().as_str() {
            "belum" | "pending" => "pending",
            "terkirim" | "synced" => "synced",
            "gagal" | "error" => "error",
            "syncing" => "syncing",
            _ => "",
        };
        let kfa_status = filter.kfa_status.trim().to_lowercase();
        let mut records: Vec<&ImmunizationRecord> = store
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
                if kfa_status == "mapped" && rec.satusehat_kfa_code.trim().is_empty() {
                    return false;
                }
                if kfa_status == "unmapped" && !rec.satusehat_kfa_code.trim().is_empty() {
                    return false;
                }
                if !search.is_empty() {
                    let hay = format!(
                        "{} {} {} {} {} {} {} {}",
                        rec.rm,
                        rec.regno,
                        rec.pasien,
                        rec.obat,
                        rec.dokter,
                        rec.nota,
                        rec.unit_asal,
                        rec.satusehat_kfa_code
                    )
                    .to_lowercase();
                    if !hay.contains(&search) {
                        return false;
                    }
                }
                true
            })
            .collect();
        records.sort_by(|a, b| (b.tanggal.as_str(), b.id).cmp(&(a.tanggal.as_str(), a.id)));
        records.into_iter().map(record_value).collect()
    }

    pub fn get(&self, id: u64) -> Option<ImmunizationRecord> {
        self.load().records.into_iter().find(|rec| rec.id == id)
    }

    pub async fn fetch_from_simrs(
        &self,
        from_ymd: &str,
        to_ymd: &str,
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
        let bytes =
            satusehat::simrs_pengeluaran_vaksin_xlsx(&config, &from_dmy, &to_dmy).await?;
        let rows = parse_vaccine_xlsx(&bytes)?;

        let now = audit::now_rfc3339();
        let mut store = self.load();
        let mut inserted = 0usize;
        let mut updated = 0usize;
        let mut skipped = 0usize;
        let mut seen = HashSet::new();

        for row in &rows {
            if !seen.insert(row.key.clone()) {
                skipped += 1;
                continue;
            }
            if let Some(existing) = store.records.iter_mut().find(|rec| rec.key == row.key) {
                if apply_row(existing, row) {
                    existing.updated_at = now.clone();
                    existing.updated_by = user.to_owned();
                    if existing.satusehat_sync_status == "synced" {
                        existing.satusehat_sync_status = "pending".to_owned();
                        existing.satusehat_sync_message =
                            "Data SIMRS berubah — perlu sinkron ulang.".to_owned();
                    }
                    updated += 1;
                }
                continue;
            }
            store.next_id += 1;
            let id = store.next_id;
            let mut record = ImmunizationRecord {
                id,
                key: row.key.clone(),
                satusehat_sync_status: "pending".to_owned(),
                created_at: now.clone(),
                updated_at: now.clone(),
                created_by: user.to_owned(),
                updated_by: user.to_owned(),
                ..ImmunizationRecord::default()
            };
            apply_row(&mut record, row);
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
                    .filter(|rec| rec.tanggal.as_str() >= from_ymd.as_str() && rec.tanggal.as_str() <= to_ymd.as_str())
                    .map(|rec| rec.obat.trim().to_owned())
                    .filter(|name| !name.is_empty())
                    .collect();
                for name in names {
                    let key = obat_key(&name);
                    if store.kfa_map.contains_key(&key) {
                        continue;
                    }
                    match resolve_kfa_auto(&token, &name).await {
                        Ok(Some(mapping)) => {
                            store.kfa_map.insert(key, mapping);
                            kfa_resolved += 1;
                        }
                        Ok(None) => kfa_unmapped += 1,
                        Err(_) => kfa_unmapped += 1,
                    }
                }
            }
        }
        apply_kfa_map_to_records(&mut store);

        let batch_names: Vec<String> = rows
            .iter()
            .map(|row| row.obat.trim().to_owned())
            .filter(|name| !name.is_empty())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let batch_from_dmy = from_ymd
            .get(0..4)
            .and_then(|year| year.parse::<i32>().ok())
            .map(|year| format!("01/01/{}", year - 1))
            .unwrap_or_else(|| from_dmy.clone());
        let batch_rows = satusehat::simrs_farmasi_ed_for_names(
            &config,
            &batch_names,
            &batch_from_dmy,
            &to_dmy,
        )
        .await
        .unwrap_or_default();
        let mut batch_matched = 0usize;
        for record in store.records.iter_mut() {
            if record.tanggal.as_str() < from_ymd.as_str()
                || record.tanggal.as_str() > to_ymd.as_str()
            {
                continue;
            }
            let Some((lot, expiry)) = pick_batch_for_record(&batch_rows, record) else {
                continue;
            };
            if record.lot_number != lot || record.expiration_date != expiry {
                record.lot_number = lot;
                record.expiration_date = expiry;
                record.updated_at = now.clone();
                record.updated_by = user.to_owned();
                if record.satusehat_sync_status == "synced" {
                    record.satusehat_sync_status = "pending".to_owned();
                    record.satusehat_sync_message =
                        "Batch/expiry vaksin diperbarui — perlu sinkron ulang.".to_owned();
                }
                batch_matched += 1;
            }
        }
        self.save(&store)?;

        Ok(json!({
            "success": true,
            "from": from_dmy,
            "to": to_dmy,
            "fetched": rows.len(),
            "inserted": inserted,
            "updated": updated,
            "skipped": skipped,
            "kfa_resolved": kfa_resolved,
            "kfa_unmapped": kfa_unmapped,
            "batch_rows": batch_rows.len(),
            "batch_matched": batch_matched,
        }))
    }

    pub async fn search_kfa(&self, query: &str) -> Result<Vec<KfaCandidate>, BridgeError> {
        let query = query.trim();
        if query.is_empty() {
            return Err(BridgeError::validation("Kata kunci KFA harus diisi."));
        }
        let config = SatusehatConfig::load();
        let api = SatusehatApi::from_config(&config).ok_or_else(|| {
            BridgeError::validation(
                "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi (Pengaturan → SatuSehat).",
            )
        })?;
        let token = api.token().await?;
        let keyword = kfa_search_keyword(query);
        kfa_search(&token, &keyword, 25)
            .await
            .map_err(|message| BridgeError::new(502, "KFA_SEARCH_FAILED", message))
    }

    pub async fn resolve_all_kfa(&self) -> Result<Value, BridgeError> {
        let config = SatusehatConfig::load();
        let api = SatusehatApi::from_config(&config).ok_or_else(|| {
            BridgeError::validation(
                "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi (Pengaturan → SatuSehat).",
            )
        })?;
        let token = api.token().await?;
        let mut store = self.load();
        let mut names: Vec<String> = Vec::new();
        for rec in &store.records {
            let name = rec.obat.trim().to_owned();
            if !name.is_empty() && !names.iter().any(|item| obat_key(item) == obat_key(&name)) {
                names.push(name);
            }
        }
        let mut resolved = 0usize;
        let mut unmapped = 0usize;
        let mut unmapped_names = Vec::new();
        for name in names {
            let key = obat_key(&name);
            if store.kfa_map.contains_key(&key) {
                continue;
            }
            match resolve_kfa_auto(&token, &name).await {
                Ok(Some(mapping)) => {
                    store.kfa_map.insert(key, mapping);
                    resolved += 1;
                }
                _ => {
                    unmapped += 1;
                    unmapped_names.push(name);
                }
            }
        }
        apply_kfa_map_to_records(&mut store);
        self.save(&store)?;
        Ok(json!({
            "success": true,
            "resolved": resolved,
            "unmapped": unmapped,
            "unmapped_names": unmapped_names,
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
                "Data Immunization tidak ditemukan.",
            ));
        };
        let config = SatusehatConfig::load();
        let name = record.obat.trim().to_owned();
        let key = obat_key(&name);
        let mapping = if kfa_code.trim().is_empty() {
            let api = SatusehatApi::from_config(&config).ok_or_else(|| {
                BridgeError::validation(
                    "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi (Pengaturan → SatuSehat).",
                )
            })?;
            let token = api.token().await?;
            resolve_kfa_auto(&token, &name)
                .await
                .map_err(|message| BridgeError::new(502, "KFA_SEARCH_FAILED", message))?
                .ok_or_else(|| {
                    BridgeError::validation(format!(
                        "Kode KFA untuk vaksin \"{name}\" tidak ditemukan otomatis; pilih salah satu kandidat."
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
                        if let Ok(items) = kfa_search(&token, &code, 10).await {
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
                kfa_code: code.clone(),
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
            if obat_key(&item.obat) != key {
                continue;
            }
            let changed = item.satusehat_kfa_code != mapping.kfa_code;
            apply_kfa(item, &mapping);
            if changed {
                item.updated_at = audit::now_rfc3339();
                item.updated_by = user.to_owned();
                if item.satusehat_sync_status == "synced" {
                    item.satusehat_sync_status = "pending".to_owned();
                    item.satusehat_sync_message =
                        "Mapping KFA berubah — perlu sinkron ulang.".to_owned();
                }
                updated += 1;
            }
        }
        self.save(&store)?;
        Ok(json!({
            "success": true,
            "kfa": mapping,
            "updated": updated,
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

    fn persist_after_sync(
        &self,
        record: &ImmunizationRecord,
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

    pub async fn sync(&self, id: u64, user: &str) -> Result<Value, BridgeError> {
        let store = self.load();
        let Some(mut record) = store.records.iter().find(|rec| rec.id == id).cloned() else {
            return Err(BridgeError::not_found(
                "NOT_FOUND",
                "Data Immunization tidak ditemukan.",
            ));
        };
        let mut kfa_map = store.kfa_map.clone();
        let config = SatusehatConfig::load();
        self.set_sync_state(id, "syncing", "", user)?;
        let prior_action = if record.satusehat_immunization_id.trim().is_empty() {
            "POST"
        } else {
            "PUT"
        };

        match sync_record(&config, &mut record, &mut kfa_map).await {
            Ok(hit) => {
                let log = json!({
                    "ts": audit::now_rfc3339(),
                    "action": hit.action,
                    "http_status": hit.http_status,
                    "success": true,
                    "message": hit.message,
                    "immunization_id": hit.id,
                    "user": user,
                });
                record.satusehat_immunization_id = hit.id.clone();
                record.satusehat_sync_status = "synced".to_owned();
                record.satusehat_sync_message = hit.message.clone();
                record.satusehat_synced_at = audit::now_rfc3339();
                record.updated_at = audit::now_rfc3339();
                record.updated_by = user.to_owned();
                self.persist_after_sync(&record, log, &kfa_map)?;
                Ok(json!({
                    "success": true,
                    "status": "synced",
                    "message": record.satusehat_sync_message,
                    "immunization_id": record.satusehat_immunization_id,
                    "http_status": hit.http_status,
                    "action": hit.action,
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
                    "immunization_id": record.satusehat_immunization_id,
                    "user": user,
                });
                record.satusehat_sync_status = "error".to_owned();
                record.satusehat_sync_message = message.clone();
                record.updated_at = audit::now_rfc3339();
                record.updated_by = user.to_owned();
                self.persist_after_sync(&record, log, &kfa_map)?;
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
                        || rec.satusehat_immunization_id.trim().is_empty()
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
                        "regno": rec.regno,
                        "rm": rec.rm,
                        "pasien": rec.pasien,
                        "obat": rec.obat,
                        "action": if success { "synced" } else { "failed" },
                        "immunization_id": result.get("immunization_id").cloned().unwrap_or(Value::Null),
                        "message": result.get("message").cloned().unwrap_or(Value::Null),
                    }));
                }
                Err(error) => {
                    failed += 1;
                    results.push(json!({
                        "id": id,
                        "regno": rec.regno,
                        "rm": rec.rm,
                        "pasien": rec.pasien,
                        "obat": rec.obat,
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

    /// Coba ulang record error yang sebelumnya gagal karena Encounter belum tersedia.
    pub async fn retry_encounter_errors(
        &self,
        limit: usize,
        user: &str,
    ) -> Result<Value, BridgeError> {
        let store = self.load();
        let mut ids: Vec<u64> = store
            .records
            .iter()
            .filter(|rec| {
                rec.satusehat_sync_status == "error"
                    && rec
                        .satusehat_sync_message
                        .contains("Encounter SATUSEHAT belum tersedia")
            })
            .map(|rec| rec.id)
            .collect();
        if limit > 0 && ids.len() > limit {
            ids.truncate(limit);
        }
        let config = SatusehatConfig::load();
        let mut synced = 0usize;
        let mut failed = 0usize;
        let mut results = Vec::new();
        for id in ids {
            let Some(record) = self.get(id) else {
                continue;
            };
            if record.satusehat_encounter_id.trim().is_empty()
                && let Err((code, message)) = self.create_encounter_for_record(&record, &config).await
            {
                failed += 1;
                results.push(json!({
                    "id": id,
                    "action": "encounter-create-failed",
                    "http_status": code,
                    "message": message,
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
                        "action": if ok { "synced" } else { "failed" },
                        "message": value.get("message").cloned().unwrap_or(Value::Null),
                    }));
                }
                Err(error) => {
                    failed += 1;
                    results.push(json!({
                        "id": id,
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

    async fn create_encounter_for_record(
        &self,
        record: &ImmunizationRecord,
        config: &SatusehatConfig,
    ) -> Result<(), (u16, String)> {
        let token = SatusehatApi::from_config(config)
            .ok_or((0u16, "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi.".to_owned()))?
            .token()
            .await
            .map_err(|error| (0u16, error.message))?;
        let tanggal = record.tanggal.trim();
        if tanggal.is_empty() || record.rm.trim().is_empty() {
            return Err((0, "Tanggal/No. RM imunisasi kosong - Encounter tidak bisa dibuat.".to_owned()));
        }
        let dmy = ymd_dmy(tanggal);
        let source = satusehat::simrs_encounter_source(
            config,
            &record.rm,
            &record.regno,
            &dmy,
            &dmy,
        )
        .await
        .map_err(|error| (error.status, error.message))?;
        let doctor = if !record.dokter.trim().is_empty() {
            record.dokter.trim().to_owned()
        } else {
            source
                .registrations
                .iter()
                .map(|row| row.dokter.trim())
                .find(|value| !value.is_empty())
                .unwrap_or("")
                .to_owned()
        };
        if doctor.is_empty() {
            return Err((0, "Nama dokter/DPJP kosong - Encounter imunisasi tidak bisa dibuat.".to_owned()));
        }
        let input = crate::pacs::eresume::patient_resolve_input_from_source(
            &record.rm,
            &record.pasien,
            &source,
        );
        let ihs = patient_resolver::resolve_patient_ihs(&token, &input)
            .await
            .map_err(|error| (0u16, error.to_string()))?;
        let (practitioner_id, _) =
            find_practitioner(config, &token, config.org_id.trim(), &doctor)
                .await
                .map_err(|error| (0u16, error.message))?
                .ok_or((0u16, format!("Practitioner \"{doctor}\" tidak ditemukan di SATUSEHAT.")))?;
        let plan = encounter::plan_for_source(&record.unit_asal, "", &source.registrations);
        let regno = if !record.regno.trim().is_empty() {
            record.regno.trim().to_owned()
        } else {
            source
                .registrations
                .iter()
                .map(|row| row.regno.trim())
                .find(|value| !value.is_empty())
                .unwrap_or("")
                .to_owned()
        };
        let params = encounter::EncounterParams {
            org_id: config.org_id.trim().to_owned(),
            regno: if regno.is_empty() {
                record.rm.trim().to_owned()
            } else {
                regno
            },
            patient_ihs: ihs.clone(),
            patient_name: if record.pasien.trim().is_empty() {
                source.patient.nama.trim().to_owned()
            } else {
                record.pasien.trim().to_owned()
            },
            practitioner_id: practitioner_id.clone(),
            practitioner_name: doctor,
            class_code: plan.class_code,
            class_display: plan.class_display,
            location_id: plan.location_id,
            location_display: plan.location_display,
            start: tanggal.to_owned(),
            end: tanggal.to_owned(),
            diagnoses: Vec::new(),
        };
        let outcome = encounter::ensure_open_encounter(&token, &params, false)
            .await
            .map_err(|error| (error.status, error.message))?;
        self.set_encounter_fields(record.id, &outcome.encounter_id, &ihs, &practitioner_id)
    }

    fn set_encounter_fields(
        &self,
        id: u64,
        encounter_id: &str,
        patient_ihs: &str,
        practitioner_id: &str,
    ) -> Result<(), (u16, String)> {
        let mut store = self.load();
        let Some(record) = store.records.iter_mut().find(|rec| rec.id == id) else {
            return Err((0, "Data Immunization tidak ditemukan.".to_owned()));
        };
        record.satusehat_encounter_id = encounter_id.trim().to_owned();
        if record.satusehat_patient_id.trim().is_empty() {
            record.satusehat_patient_id = patient_ihs.trim().to_owned();
        }
        if record.satusehat_practitioner_id.trim().is_empty() {
            record.satusehat_practitioner_id = practitioner_id.trim().to_owned();
        }
        record.updated_at = audit::now_rfc3339();
        self.save(&store).map_err(|error| (0u16, error.message))
    }

    /// Tarik laporan pengeluaran vaksin periode tertentu lalu sinkronkan yang belum terkirim/berubah.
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
            self.fetch_from_simrs(&from_ymd, &to_ymd, "cron").await?
        };
        let store = self.load();
        let mut ranked: Vec<(u8, u64)> = store
            .records
            .iter()
            .filter(|rec| {
                rec.tanggal.as_str() >= from_ymd.as_str()
                    && rec.tanggal.as_str() <= to_ymd.as_str()
                    && !(rec.satusehat_sync_status == "error"
                        && crate::pacs::retry::is_permanent_error(&rec.satusehat_sync_message))
                    && (rec.satusehat_sync_status != "synced"
                        || rec.satusehat_immunization_id.trim().is_empty()
                        || rec.satusehat_synced_at.as_str() < rec.updated_at.as_str())
            })
            .map(|rec| {
                let priority = if rec.satusehat_sync_status == "error" {
                    1
                } else {
                    0
                };
                (priority, rec.id)
            })
            .collect();
        // Pending diproses lebih dulu supaya record error yang berulang tidak menghabiskan limit.
        ranked.sort_by_key(|(priority, id)| (*priority, *id));
        let mut targets: Vec<u64> = ranked.into_iter().map(|(_, id)| id).collect();
        if limit > 0 && targets.len() > limit {
            targets.truncate(limit);
        }
        let config = SatusehatConfig::load();
        let mut results = Vec::new();
        let mut synced = 0usize;
        let mut failed = 0usize;
        for id in targets {
            let Some(rec) = self.get(id) else {
                continue;
            };
            if !dry_run && rec.satusehat_encounter_id.trim().is_empty() {
                let _ = self.create_encounter_for_record(&rec, &config).await;
            }
            if dry_run {
                results.push(json!({
                    "id": id,
                    "regno": rec.regno,
                    "rm": rec.rm,
                    "pasien": rec.pasien,
                    "obat": rec.obat,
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
                        "regno": rec.regno,
                        "rm": rec.rm,
                        "pasien": rec.pasien,
                        "obat": rec.obat,
                        "action": if success { "synced" } else { "failed" },
                        "immunization_id": result.get("immunization_id").cloned().unwrap_or(Value::Null),
                        "message": result.get("message").cloned().unwrap_or(Value::Null),
                    }));
                }
                Err(error) => {
                    failed += 1;
                    results.push(json!({
                        "id": id,
                        "regno": rec.regno,
                        "rm": rec.rm,
                        "pasien": rec.pasien,
                        "obat": rec.obat,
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
}

fn parse_vaccine_xlsx(bytes: &[u8]) -> Result<Vec<VaccineRow>, BridgeError> {
    let mut workbook = open_workbook_auto_from_rs(Cursor::new(bytes.to_vec())).map_err(|error| {
        BridgeError::new(
            502,
            "SIMRS_VAKSIN_PARSE",
            format!("Gagal membaca file Excel laporan vaksin SIMRS: {error}"),
        )
    })?;
    let Some(sheet_name) = workbook.sheet_names().first().cloned() else {
        return Err(BridgeError::new(
            502,
            "SIMRS_VAKSIN_PARSE",
            "File Excel laporan vaksin SIMRS tidak memiliki sheet.",
        ));
    };
    let range = workbook.worksheet_range(&sheet_name).map_err(|error| {
        BridgeError::new(
            502,
            "SIMRS_VAKSIN_PARSE",
            format!("Gagal membaca sheet laporan vaksin SIMRS: {error}"),
        )
    })?;
    let table: Vec<Vec<String>> = range
        .rows()
        .map(|row| row.iter().map(cell_text).collect())
        .collect();
    Ok(parse_vaccine_table(&table))
}

fn cell_text(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(value) => value.trim().to_owned(),
        Data::Float(value) => {
            if value.fract() == 0.0 {
                format!("{}", *value as i64)
            } else {
                value.to_string()
            }
        }
        Data::Int(value) => value.to_string(),
        Data::Bool(value) => value.to_string(),
        Data::DateTime(value) => value.as_f64().to_string(),
        Data::DateTimeIso(value) => value.clone(),
        Data::DurationIso(value) => value.clone(),
        Data::Error(_) => String::new(),
    }
}

fn parse_vaccine_table(table: &[Vec<String>]) -> Vec<VaccineRow> {
    if table.is_empty() {
        return Vec::new();
    }
    let header = &table[0];
    let find_col = |names: &[&str]| -> Option<usize> {
        header.iter().position(|cell| {
            let normalized = cell.trim().to_uppercase();
            names.iter().any(|name| normalized == *name)
        })
    };
    let col_rm = find_col(&["RM"]);
    let col_regno = find_col(&["REGNO"]);
    let col_nota = find_col(&["NOTA"]);
    let col_tanggal = find_col(&["TANGGAL"]);
    let col_pasien = find_col(&["PASIEN"]);
    let col_lahir = find_col(&["TGLLAHIR", "TGL LAHIR"]);
    let col_alamat = find_col(&["ALAMAT"]);
    let col_obat = find_col(&["OBAT"]);
    let col_kelompok = find_col(&["KELOMPOK"]);
    let col_jumlah = find_col(&["JUMLAH"]);
    let col_dokter = find_col(&["DOKTER"]);
    let col_unit = find_col(&["UNIT ASAL"]);
    let col_penanggung = find_col(&["PENANGGUNG"]);
    let Some(col_regno) = col_regno else {
        return Vec::new();
    };
    let Some(col_obat) = col_obat else {
        return Vec::new();
    };
    let pick = |row: &[String], col: Option<usize>| -> String {
        col.and_then(|index| row.get(index))
            .map(|value| value.trim().to_owned())
            .unwrap_or_default()
    };
    let mut rows = Vec::new();
    for line in table.iter().skip(1) {
        let regno = pick(line, Some(col_regno));
        let obat = pick(line, Some(col_obat));
        if regno.is_empty() || obat.is_empty() {
            continue;
        }
        let nota = pick(line, col_nota);
        let tanggal_raw = pick(line, col_tanggal);
        let tanggal = normalize_ymd(&tanggal_raw);
        let key = format!(
            "{}|{}|{}",
            regno.to_uppercase(),
            nota.to_uppercase(),
            obat.to_uppercase()
        );
        rows.push(VaccineRow {
            key,
            regno,
            rm: pick(line, col_rm),
            nota,
            tanggal,
            pasien: pick(line, col_pasien),
            tgl_lahir: pick(line, col_lahir),
            alamat: pick(line, col_alamat),
            obat,
            kelompok: pick(line, col_kelompok),
            jumlah: pick(line, col_jumlah),
            dokter: pick(line, col_dokter),
            unit_asal: pick(line, col_unit),
            penanggung: pick(line, col_penanggung),
        });
    }
    rows
}

fn apply_row(record: &mut ImmunizationRecord, row: &VaccineRow) -> bool {
    let mut changed = false;
    let mut assign = |target: &mut String, value: &str| {
        if target != value {
            *target = value.to_owned();
            changed = true;
        }
    };
    assign(&mut record.regno, &row.regno);
    assign(&mut record.rm, &row.rm);
    assign(&mut record.nota, &row.nota);
    assign(&mut record.tanggal, &row.tanggal);
    assign(&mut record.pasien, &row.pasien);
    assign(&mut record.tgl_lahir, &row.tgl_lahir);
    assign(&mut record.alamat, &row.alamat);
    assign(&mut record.obat, &row.obat);
    assign(&mut record.kelompok, &row.kelompok);
    assign(&mut record.jumlah, &row.jumlah);
    assign(&mut record.dokter, &row.dokter);
    assign(&mut record.unit_asal, &row.unit_asal);
    assign(&mut record.penanggung, &row.penanggung);
    changed
}

fn pick_batch_for_record(
    batch_rows: &[satusehat::SimrsBatchRow],
    record: &ImmunizationRecord,
) -> Option<(String, String)> {
    let target = record
        .obat
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase();
    let tanggal = record.tanggal.trim();
    if target.is_empty() || tanggal.len() < 10 {
        return None;
    }
    let mut best: Option<(&satusehat::SimrsBatchRow, String, String)> = None;
    for row in batch_rows {
        let nama = row
            .nama
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_uppercase();
        if nama != target || row.batch.trim().is_empty() || row.ed.len() < 10 {
            continue;
        }
        if !row.tgl_faktur.is_empty() && row.tgl_faktur.as_str() > tanggal {
            continue;
        }
        if row.ed.as_str() < tanggal {
            continue;
        }
        let better = match &best {
            None => true,
            Some((current, current_ed, current_faktur)) => {
                row.ed.as_str() < current_ed.as_str()
                    || (row.ed.as_str() == current_ed.as_str()
                        && row.tgl_faktur.as_str() > current_faktur.as_str())
                    || (row.ed.as_str() == current_ed.as_str()
                        && row.tgl_faktur.as_str() == current_faktur.as_str()
                        && row.batch.as_str() < current.batch.as_str())
            }
        };
        if better {
            best = Some((row, row.ed.clone(), row.tgl_faktur.clone()));
        }
    }
    let (row, ed, _) = best?;
    Some((row.batch.trim().to_owned(), ed))
}

fn apply_kfa(record: &mut ImmunizationRecord, mapping: &KfaMapping) {
    record.satusehat_kfa_code = mapping.kfa_code.clone();
    record.satusehat_kfa_name = mapping.name.clone();
    record.satusehat_kfa_brand = mapping.brand.clone();
    record.satusehat_kfa_type = mapping.product_type.clone();
    record.satusehat_kfa_source = mapping.source.clone();
}

fn apply_kfa_map_to_records(store: &mut ImmunizationStore) {
    for record in &mut store.records {
        if record.satusehat_kfa_code.trim().is_empty() {
            if let Some(mapping) = store.kfa_map.get(&obat_key(&record.obat)) {
                apply_kfa(record, mapping);
            }
        }
    }
}

fn ymd_dmy(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 10 && value.as_bytes().get(4) == Some(&b'-') {
        return format!("{}/{}/{}", &value[8..10], &value[5..7], &value[0..4]);
    }
    value.to_owned()
}

fn obat_key(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase()
}

fn ymd_to_dmy(ymd: &str) -> String {
    if ymd.len() >= 10 && ymd.as_bytes().get(4) == Some(&b'-') {
        return format!("{}/{}/{}", &ymd[8..10], &ymd[5..7], &ymd[0..4]);
    }
    ymd.to_owned()
}

fn sync_label(value: &str) -> String {
    match value {
        "synced" => "Terkirim",
        "error" => "Gagal",
        "syncing" => "Menyinkronkan",
        "pending" => "Belum Sinkron",
        _ => value,
    }
    .to_owned()
}

pub fn record_value(rec: &ImmunizationRecord) -> Value {
    let sync_status = if rec.satusehat_sync_status.trim().is_empty() {
        "pending"
    } else {
        rec.satusehat_sync_status.as_str()
    };
    json!({
        "id": rec.id,
        "key": rec.key,
        "regno": rec.regno,
        "rm": rec.rm,
        "nota": rec.nota,
        "tanggal": rec.tanggal,
        "pasien": rec.pasien,
        "tgl_lahir": rec.tgl_lahir,
        "alamat": rec.alamat,
        "obat": rec.obat,
        "kelompok": rec.kelompok,
        "jumlah": rec.jumlah,
        "dokter": rec.dokter,
        "unit_asal": rec.unit_asal,
        "penanggung": rec.penanggung,
        "satusehat_immunization_id": rec.satusehat_immunization_id,
        "satusehat_immunization_status": rec.satusehat_immunization_status,
        "satusehat_patient_id": rec.satusehat_patient_id,
        "satusehat_encounter_id": rec.satusehat_encounter_id,
        "satusehat_practitioner_id": rec.satusehat_practitioner_id,
        "lot_number": rec.lot_number,
        "expiration_date": rec.expiration_date,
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
        "created_at": rec.created_at,
        "updated_at": rec.updated_at,
        "created_by": rec.created_by,
        "updated_by": rec.updated_by,
    })
}

struct SyncHit {
    id: String,
    action: String,
    http_status: u16,
    message: String,
}

async fn sync_record(
    config: &SatusehatConfig,
    record: &mut ImmunizationRecord,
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
    if record.regno.trim().is_empty() && record.rm.trim().is_empty() {
        return Err((0, "Regno/No. RM data vaksin SIMRS kosong.".to_owned()));
    }

    if record.satusehat_encounter_id.trim().is_empty() {
        let tanggal = record.tanggal.trim();
        let mut row =
            satusehat::simrs_find_encounter(config, &record.rm, &record.regno, tanggal, "RANAP")
                .await
                .map_err(|error| (0u16, error.message))?;
        if row.is_none() {
            row = satusehat::simrs_find_encounter(
                config,
                &record.rm,
                &record.regno,
                tanggal,
                "RAJAL",
            )
            .await
            .map_err(|error| (0u16, error.message))?;
        }
        if let Some(row) = row {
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
            if record.pasien.trim().is_empty() {
                record.pasien = row.nama.trim().to_owned();
            }
            if record.dokter.trim().is_empty() {
                record.dokter = row.dpjp.trim().to_owned();
            }
        } else {
            // Fallback: pakai Encounter yang sudah dibuat RIS untuk E-Resume dengan Regno sama.
            let resume = crate::pacs::eresume::ResumeService::new()
                .find_encounter_by_regno(&record.regno);
            let Some(resume) = resume else {
                return Err((
                    0,
                    format!(
                        "Encounter SATUSEHAT belum tersedia untuk Regno {} (No. RM {}). Pastikan kunjungan sudah berstatus \"Terkirim\" di monitoring SATUSEHAT SIMRS atau Encounter E-Resume sudah dibuat.",
                        record.regno.trim(),
                        record.rm.trim()
                    ),
                ));
            };
            record.satusehat_encounter_id = resume.satusehat_encounter_id.trim().to_owned();
            if record.satusehat_patient_id.trim().is_empty() {
                record.satusehat_patient_id = resume.satusehat_patient_id.trim().to_owned();
            }
            if record.satusehat_practitioner_id.trim().is_empty() {
                record.satusehat_practitioner_id =
                    resume.satusehat_practitioner_id.trim().to_owned();
            }
            if record.pasien.trim().is_empty() {
                record.pasien = resume.nama.trim().to_owned();
            }
            if record.dokter.trim().is_empty() {
                record.dokter = resume.dpjp.trim().to_owned();
            }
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
            "IHS ID pasien belum tersedia/tidak ditemukan di monitoring SATUSEHAT SIMRS.".to_owned(),
        ));
    }

    let api = SatusehatApi::from_config(config)
        .ok_or((0u16, "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi.".to_owned()))?;
    let token = api.token().await.map_err(|error| (0u16, error.message))?;

    let key = obat_key(&record.obat);
    if record.satusehat_kfa_code.trim().is_empty() {
        let mapping = if let Some(existing) = kfa_map.get(&key).cloned() {
            existing
        } else {
            match resolve_kfa_auto(&token, &record.obat).await {
                Ok(Some(mapping)) => {
                    kfa_map.insert(key.clone(), mapping.clone());
                    mapping
                }
                Ok(None) => {
                    return Err((
                        0,
                        format!(
                            "Kode KFA vaksin \"{}\" belum bisa ditentukan otomatis; pilih kode KFA manual di tab Imunisasi.",
                            record.obat.trim()
                        ),
                    ));
                }
                Err(message) => return Err((0, message)),
            }
        };
        apply_kfa(record, &mapping);
    }
    let kfa_code = record.satusehat_kfa_code.trim().to_owned();
    if kfa_code.is_empty() {
        return Err((0, "Kode KFA vaksin belum tersedia.".to_owned()));
    }

    let mut warning = String::new();
    if record.satusehat_practitioner_id.trim().is_empty() && !record.dokter.trim().is_empty() {
        match find_practitioner(config, &token, config.org_id.trim(), record.dokter.trim()).await {
            Ok(Some((id, _display))) => {
                record.satusehat_practitioner_id = id;
            }
            Ok(None) => {
                warning = format!(
                    "Practitioner \"{}\" tidak ditemukan di SATUSEHAT; Immunization dikirim tanpa performer.",
                    record.dokter.trim()
                );
            }
            Err(error) => {
                warning = format!(
                    "Gagal mencari Practitioner \"{}\": {}",
                    record.dokter.trim(),
                    error.message
                );
            }
        }
    }

    let previous_id = record.satusehat_immunization_id.trim().to_owned();
    let action = if previous_id.is_empty() { "POST" } else { "PUT" };
    record.satusehat_immunization_status = "completed".to_owned();
    let payload = build_immunization_payload(config, record, action == "PUT");
    let body_text = serde_json::to_string(&payload)
        .map_err(|error| (0u16, format!("Gagal encode payload Immunization: {error}")))?;
    let url = if action == "POST" {
        format!("{SATUSEHAT_BASE}/fhir-r4/v1/Immunization")
    } else {
        format!(
            "{SATUSEHAT_BASE}/fhir-r4/v1/Immunization/{}",
            encode(&previous_id)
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
    let status = response.status;
    let body = response.body;
    let decoded: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        return Err((status, extract_fhir_error(&decoded, &body, status)));
    }
    let new_id = decoded
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| previous_id.clone());
    if new_id.is_empty() {
        return Err((status, "Respons SATUSEHAT tidak memuat ID Immunization.".to_owned()));
    }
    let mut message = if action == "POST" {
        "Immunization berhasil dibuat di SATUSEHAT.".to_owned()
    } else {
        "Immunization berhasil diperbarui di SATUSEHAT.".to_owned()
    };
    if !warning.is_empty() {
        message = format!("{message} Catatan: {warning}");
    }
    Ok(SyncHit {
        id: new_id,
        action: action.to_owned(),
        http_status: status,
        message,
    })
}

fn build_immunization_payload(
    config: &SatusehatConfig,
    record: &ImmunizationRecord,
    include_id: bool,
) -> Value {
    let occurrence = if record.tanggal.trim().len() >= 10 {
        format!("{}T00:00:00+07:00", record.tanggal.trim())
    } else {
        record.tanggal.trim().to_owned()
    };
    let display = if !record.satusehat_kfa_brand.trim().is_empty() {
        record.satusehat_kfa_brand.trim().to_owned()
    } else if !record.satusehat_kfa_name.trim().is_empty() {
        record.satusehat_kfa_name.trim().to_owned()
    } else {
        record.obat.trim().to_owned()
    };
    let mut payload = json!({
        "resourceType": "Immunization",
        "meta": { "profile": [IMMUNIZATION_PROFILE] },
        "status": "completed",
        "vaccineCode": {
            "coding": [{
                "system": KFA_SYSTEM,
                "code": record.satusehat_kfa_code.trim(),
                "display": display
            }],
            "text": record.obat.trim()
        },
        "patient": {
            "reference": format!("Patient/{}", record.satusehat_patient_id.trim()),
            "display": record.pasien.trim()
        },
        "encounter": {
            "reference": format!("Encounter/{}", record.satusehat_encounter_id.trim())
        },
        "occurrenceDateTime": occurrence,
        "primarySource": true,
        "lotNumber": if record.lot_number.trim().is_empty() {
            "TIDAK DIKETAHUI"
        } else {
            record.lot_number.trim()
        },
        "expirationDate": if record.expiration_date.trim().is_empty() {
            "2099-12-31"
        } else {
            record.expiration_date.trim()
        },
        "reasonCode": [{
            "coding": [{
                "system": "http://snomed.info/sct",
                "code": "33879002",
                "display": "Active immunization"
            }],
            "text": "Imunisasi rutin"
        }],
        "protocolApplied": [{
            "doseNumberPositiveInt": 1
        }]
    });
    if include_id && !record.satusehat_immunization_id.trim().is_empty() {
        payload["id"] = json!(record.satusehat_immunization_id.trim());
    }
    if !record.satusehat_practitioner_id.trim().is_empty() {
        payload["performer"] = json!([{
            "function": {
                "coding": [{
                    "system": "http://terminology.hl7.org/CodeSystem/v2-0443",
                    "code": "AP",
                    "display": "Administering Provider"
                }]
            },
            "actor": {
                "reference": format!("Practitioner/{}", record.satusehat_practitioner_id.trim()),
                "display": record.dokter.trim()
            }
        }]);
    }
    if !config.org_id.trim().is_empty() {
        payload["meta"]["tag"] = json!([{
            "system": "http://sys-ids.kemkes.go.id/organization",
            "code": config.org_id.trim()
        }]);
    }
    payload
}

pub(crate) async fn kfa_search(
    token: &str,
    keyword: &str,
    size: usize,
) -> Result<Vec<KfaCandidate>, String> {
    let url = format!(
        "{KFA_SEARCH_URL}?page=1&size={size}&product_type=MEDICATION&keyword={}",
        encode(keyword.trim())
    );
    let headers = vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("Accept".to_owned(), "application/json".to_owned()),
    ];
    let response = crate::pacs::ss_http::request("GET", &url, &headers, None, 30)
        .await
        .map_err(|error| format!("Koneksi ke API KFA SATUSEHAT gagal: {error}"))?;
    if !(200..300).contains(&response.status) {
        return Err(format!(
            "Gagal mengambil master KFA SATUSEHAT (HTTP {}).",
            response.status
        ));
    }
    let Ok(value) = serde_json::from_str::<Value>(&response.body) else {
        return Ok(Vec::new());
    };
    let items = value
        .get("items")
        .and_then(|items| items.get("data"))
        .and_then(Value::as_array)
        .or_else(|| value.get("items").and_then(Value::as_array));
    Ok(items
        .map(|list| {
            list.iter()
                .filter_map(KfaCandidate::from_value)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default())
}

fn kfa_search_keyword(name: &str) -> String {
    let up = name.trim().to_uppercase();
    if up.contains("POLIO") {
        if up.contains("IPV") {
            return "vaksin poliomyelitis inaktif ipv".to_owned();
        }
        if up.contains("10") {
            return "bivalent oral poliomyelitis 10".to_owned();
        }
        return "poliomyelitis oral".to_owned();
    }
    if up.contains("HB UNIJECT") || up.contains("HEPATITIS B") || up.contains(" (HBO)") {
        return "hepatitis b 10 mcg 0.5".to_owned();
    }
    if up.contains("TETAGAM") {
        return "tetagam".to_owned();
    }
    if up.contains("ATS") || up.contains("TETANUS") {
        return "anti tetanus 1500".to_owned();
    }
    if up.contains("VAXIGRIP") {
        return "vaxigrip tiv".to_owned();
    }
    if up.contains("HEXAXIM") {
        return "hexaxim".to_owned();
    }
    if up.contains("GARDASIL") {
        return if up.contains("9") {
            "gardasil 9".to_owned()
        } else {
            "gardasil".to_owned()
        };
    }
    if up.contains("PREVENAR") {
        return if up.contains("20") {
            "prevenar 20".to_owned()
        } else {
            "prevenar 13".to_owned()
        };
    }
    if up.contains("INFANRIX") {
        return "infanrix hexa".to_owned();
    }
    if up.contains("MMR") {
        return "measles mumps rubella".to_owned();
    }
    if up.contains("ROTARIX") {
        return "rotarix".to_owned();
    }
    if up.contains("MENIVAK") {
        return "menivax acyw".to_owned();
    }
    if up.contains("ROTAVAX") || up.contains("ROTAVAC") {
        return "rotavac".to_owned();
    }
    if up.contains("INLIVE") {
        return "inlive".to_owned();
    }
    let cleaned: String = up
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { ' ' })
        .collect();
    cleaned
        .split_whitespace()
        .filter(|token| {
            !matches!(
                *token,
                "VAKSIN" | "INJ" | "INJEKSI" | "PROGRAM" | "DINKES" | "DOSIS" | "DS"
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

async fn resolve_kfa_auto(token: &str, name: &str) -> Result<Option<KfaMapping>, String> {
    let keyword = kfa_search_keyword(name);
    if keyword.trim().is_empty() {
        return Ok(None);
    }
    let candidates = kfa_search(token, &keyword, 20).await?;
    Ok(pick_best_kfa(name, &keyword, &candidates).map(|candidate| KfaMapping {
        kfa_code: candidate.kfa_code.clone(),
        name: candidate.name.clone(),
        brand: candidate.brand.clone(),
        product_type: candidate.product_type.clone(),
        source: "auto".to_owned(),
        updated_at: audit::now_rfc3339(),
    }))
}

fn pick_best_kfa<'a>(
    name: &str,
    keyword: &str,
    candidates: &'a [KfaCandidate],
) -> Option<&'a KfaCandidate> {
    let up = name.trim().to_uppercase();
    let keyword_tokens: Vec<String> = keyword
        .to_uppercase()
        .split_whitespace()
        .map(str::to_owned)
        .filter(|token| token.len() > 1)
        .collect();
    let mut best: Option<(&KfaCandidate, i32)> = None;
    for candidate in candidates {
        let type_name = candidate.product_type.to_uppercase();
        if !(type_name.contains("VAKSIN") || type_name.contains("OBAT")) {
            continue;
        }
        let brand = candidate.brand.to_uppercase();
        let full = format!(
            "{} {} {}",
            brand,
            candidate.name.to_uppercase(),
            type_name
        );
        let mut score = if type_name.contains("VAKSIN") { 6 } else { 2 };
        let mut token_hits = 0;
        for token in &keyword_tokens {
            if full.contains(token.as_str()) {
                score += 10;
                token_hits += 1;
            }
        }
        if token_hits == 0 {
            continue;
        }
        let brand_tokens: Vec<&str> = brand
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .filter(|token| {
                token.len() > 1
                    && !matches!(*token, "VAKSIN" | "VACCINE" | "TYPES" | "TYPE" | "INJ")
            })
            .collect();
        for token in brand_tokens {
            if up.contains(token) {
                score += 12;
            }
        }
        if let Some(first_keyword) = keyword_tokens.first() {
            if !brand.is_empty() && brand.contains(first_keyword.as_str()) {
                score += 10;
            }
        }
        if up.contains("HB UNIJECT") || up.contains("HEPATITIS B") || up.contains(" (HBO)") {
            if full.contains("HEPATITIS B") {
                score += 25;
            }
            if full.contains("10 MCG") {
                score += 30;
            }
            if full.contains("SURFACE ANTIGEN") {
                score += 10;
            }
            if full.contains("DTP")
                || full.contains("DIFTERI")
                || full.contains("DIPHTHERIAE")
                || full.contains("PERTUSSIS")
                || full.contains("HEXAXIM")
                || full.contains("INFANRIX")
                || full.contains("HEXASIIL")
            {
                score -= 80;
            }
        }
        if up.contains("10 DOSIS") || up.contains("10 DS") {
            if full.contains("(10,") || full.contains(", 10,") {
                score += 35;
            } else if full.contains("(20,") || full.contains(", 20,") {
                score -= 20;
            }
        }
        if up.contains("5 DS") || up.contains("5 DOSIS") {
            if full.contains("(5,") || full.contains(", 5,") {
                score += 25;
            } else if full.contains("(10,") || full.contains("(20,") {
                score -= 15;
            }
        }
        if up.contains("1.500") || up.contains("1500") {
            if full.contains("1.500") || brand.contains("1500") || brand.contains("1.500") {
                score += 35;
            } else if brand.contains("20.000") || brand.contains("20000") {
                score -= 30;
            }
        }
        if up.contains("IPV") {
            if full.contains("INAKTIF") || full.contains("INACTIVATED") || full.contains("IPV") {
                score += 35;
            }
            if full.contains("ORAL") || full.contains("OPV") {
                score -= 35;
            }
        }
        if up.contains("TIV") {
            if full.contains(" TIV ") || brand.ends_with(" TIV") || full.contains(" TIV ") {
                score += 30;
            }
            if full.contains("TETRA") {
                score -= 25;
            }
        }
        if up.contains("HBO") || up.contains("UNIJECT") {
            if full.contains("10 MCG") {
                score += 25;
            }
            if full.contains("0.5") || full.contains("0,5") {
                score += 10;
            }
            if full.contains("20 MCG") && !full.contains("10 MCG") {
                score -= 20;
            }
        }
        if up.contains("GARDASIL") && up.contains("9") {
            if brand.contains("9") || full.contains("TYPE 31") || full.contains("TYPE 45") {
                score += 30;
            } else if full.contains("QUADRIVALENT") {
                score -= 25;
            }
        }
        if up.contains("PREVENAR") && up.contains("13") && brand.contains("13") {
            score += 25;
        }
        if up.contains("PREVENAR") && up.contains("20") {
            if brand.contains("20") {
                score += 30;
            } else if brand.contains("13") {
                score -= 30;
            }
        }
        if up.contains("MMR") {
            if full.contains("MUMPS") && full.contains("RUBELLA") && full.contains("MEASLES") {
                score += 25;
            }
            if full.contains("VARICELLA") {
                score -= 15;
            }
            if brand.contains("M-M-R") || brand.contains("PRIORIX") {
                score += 15;
            }
        }
        if up.contains("INLIVE") && full.contains("INLIVE") {
            score += 40;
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

    fn sample_table() -> Vec<Vec<String>> {
        [
            &[
                "RM", "REGNO", "NOTA", "TANGGAL", "PASIEN", "TGLLAHIR", "ALAMAT", "OBAT",
                "KELOMPOK", "JUMLAH", "DOKTER", "UNIT ASAL", "PENANGGUNG",
            ][..],
            &[
                "A052430",
                "A261200741",
                "R2612000619",
                "02/12/2026",
                "LUPI ZAHRANISdr",
                "11/05/2005",
                "DUSUN KRAJAN",
                "ATS 1.500 UI INJ (BIOSAT 1,5)*",
                "VACCINE & SERUM (REGULER)",
                "1",
                "dr. Nur Fadhilah Fitryanti",
                "INSTALASI GAWAT DARURAT",
                "NY. ERNA",
            ][..],
        ]
        .iter()
        .map(|row| row.iter().map(|cell| (*cell).to_owned()).collect())
        .collect()
    }

    #[test]
    fn parses_vaccine_table_columns() {
        let rows = parse_vaccine_table(&sample_table());
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.regno, "A261200741");
        assert_eq!(row.rm, "A052430");
        assert_eq!(row.tanggal, "2026-12-02");
        assert_eq!(row.obat, "ATS 1.500 UI INJ (BIOSAT 1,5)*");
        assert_eq!(row.dokter, "dr. Nur Fadhilah Fitryanti");
        assert_eq!(row.key, "A261200741|R2612000619|ATS 1.500 UI INJ (BIOSAT 1,5)*");
    }

    #[test]
    fn maps_simrs_vaccine_names_to_kfa_keywords() {
        assert_eq!(kfa_search_keyword("VAKSIN POLIO / 10 DOSIS # DINKES #"), "bivalent oral poliomyelitis 10");
        assert_eq!(kfa_search_keyword("VAKSIN POLIO IPV 5 DS"), "vaksin poliomyelitis inaktif ipv");
        assert_eq!(kfa_search_keyword("VAKSIN HB UNIJECT ANAK (HBO) # DINKES #"), "hepatitis b 10 mcg 0.5");
        assert_eq!(kfa_search_keyword("VAKSIN PREVENAR INJ 20 VALENT"), "prevenar 20");
        assert_eq!(kfa_search_keyword("VAKSIN GARDASIL 9 INJ"), "gardasil 9");
        assert_eq!(kfa_search_keyword("VAKSIN ROTAVAX (Program Dinkes)"), "rotavac");
    }

    #[test]
    fn picks_kfa_candidate_with_dose_and_brand_score() {
        let candidates = vec![
            KfaCandidate {
                kfa_code: "93004968".to_owned(),
                name: "Vaksin Poliomyelitis Type 1; 3 Live Attenuated Tetes Oral (20, BIO FARMA)".to_owned(),
                brand: "BIVALENT ORAL POLIOMYELITIS VACCINE TYPES 1& 3".to_owned(),
                product_type: "Vaksin".to_owned(),
                ..KfaCandidate::default()
            },
            KfaCandidate {
                kfa_code: "93004972".to_owned(),
                name: "Vaksin Poliomyelitis Type 1; 3 Live Attenuated Tetes Oral (10, BIO FARMA)".to_owned(),
                brand: "BIVALENT ORAL POLIOMYELITIS VACCINE TYPES 1& 3".to_owned(),
                product_type: "Vaksin".to_owned(),
                ..KfaCandidate::default()
            },
        ];
        let chosen = pick_best_kfa(
            "VAKSIN POLIO / 10 DOSIS # DINKES #",
            "bivalent oral poliomyelitis 10",
            &candidates,
        )
        .expect("kandidat polio");
        assert_eq!(chosen.kfa_code, "93004972");
    }

    #[test]
    fn picks_hepatitis_b_over_dtp_hb_combination() {
        let candidates = vec![
            KfaCandidate {
                kfa_code: "93023043".to_owned(),
                name: "Vaksin DTP-HB 10".to_owned(),
                brand: "VAKSIN DTP-HB 10".to_owned(),
                product_type: "Vaksin".to_owned(),
                ..KfaCandidate::default()
            },
            KfaCandidate {
                kfa_code: "93026075".to_owned(),
                name: "Vaksin Hepatitis B Surface Antigen Recombinant 10 mcg Injeksi (0.5 ml, VAKSIN HEPATITIS B REKOMBINAN)".to_owned(),
                brand: "VAKSIN HEPATITIS B REKOMBINAN".to_owned(),
                product_type: "Vaksin".to_owned(),
                ..KfaCandidate::default()
            },
        ];
        let chosen = pick_best_kfa(
            "VAKSIN HB UNIJECT ANAK (HBO) # DINKES #",
            "hepatitis b 10 mcg 0.5",
            &candidates,
        )
        .expect("kandidat hepatitis B");
        assert_eq!(chosen.kfa_code, "93026075");
    }

    #[test]
    fn picks_earliest_valid_batch_before_administration_date() {
        let record = ImmunizationRecord {
            obat: "ATS 1.500 UI INJ (BIOSAT 1,5)*".to_owned(),
            tanggal: "2026-12-02".to_owned(),
            ..ImmunizationRecord::default()
        };
        let rows = vec![
            satusehat::SimrsBatchRow {
                nama: "ATS 1.500 UI INJ (BIOSAT 1,5)*".to_owned(),
                batch: "LATER".to_owned(),
                ed: "2028-01-01".to_owned(),
                tgl_faktur: "2026-11-20".to_owned(),
                ..satusehat::SimrsBatchRow::default()
            },
            satusehat::SimrsBatchRow {
                nama: "ATS 1.500 UI INJ (BIOSAT 1,5)*".to_owned(),
                batch: "FEFO".to_owned(),
                ed: "2027-11-13".to_owned(),
                tgl_faktur: "2026-11-12".to_owned(),
                ..satusehat::SimrsBatchRow::default()
            },
            satusehat::SimrsBatchRow {
                nama: "ATS 1.500 UI INJ (BIOSAT 1,5)*".to_owned(),
                batch: "EXPIRED".to_owned(),
                ed: "2026-12-01".to_owned(),
                tgl_faktur: "2026-11-01".to_owned(),
                ..satusehat::SimrsBatchRow::default()
            },
        ];
        let (batch, ed) = pick_batch_for_record(&rows, &record).expect("batch valid");
        assert_eq!(batch, "FEFO");
        assert_eq!(ed, "2027-11-13");
    }

    #[test]
    fn builds_immunization_payload_with_performer() {
        let config = SatusehatConfig {
            org_id: "100149111".to_owned(),
            ..SatusehatConfig::default()
        };
        let record = ImmunizationRecord {
            id: 1,
            regno: "A261200741".to_owned(),
            rm: "A052430".to_owned(),
            tanggal: "2026-12-02".to_owned(),
            pasien: "LUPI ZAHRANISdr".to_owned(),
            obat: "ATS 1.500 UI INJ (BIOSAT 1,5)*".to_owned(),
            dokter: "dr. Nur Fadhilah Fitryanti".to_owned(),
            satusehat_patient_id: "P04759013684".to_owned(),
            satusehat_encounter_id: "enc-1".to_owned(),
            satusehat_practitioner_id: "13075072096".to_owned(),
            satusehat_kfa_code: "93015690".to_owned(),
            satusehat_kfa_name: "Serum Anti Clostridium tetani Equine Kuda 1500 IU/mL Injeksi".to_owned(),
            satusehat_kfa_brand: "SERUM ANTI TETANUS (KUDA) 1.500 IU".to_owned(),
            ..ImmunizationRecord::default()
        };
        let payload = build_immunization_payload(&config, &record, false);
        assert_eq!(payload["resourceType"], "Immunization");
        assert_eq!(payload["status"], "completed");
        assert_eq!(payload["vaccineCode"]["coding"][0]["system"], KFA_SYSTEM);
        assert_eq!(payload["vaccineCode"]["coding"][0]["code"], "93015690");
        assert_eq!(payload["patient"]["reference"], "Patient/P04759013684");
        assert_eq!(payload["encounter"]["reference"], "Encounter/enc-1");
        assert_eq!(payload["occurrenceDateTime"], "2026-12-02T00:00:00+07:00");
        assert_eq!(payload["lotNumber"], "TIDAK DIKETAHUI");
        assert_eq!(payload["expirationDate"], "2099-12-31");
        assert_eq!(payload["reasonCode"][0]["coding"][0]["code"], "33879002");
        assert_eq!(payload["protocolApplied"][0]["doseNumberPositiveInt"], 1);
        assert_eq!(payload["performer"][0]["actor"]["reference"], "Practitioner/13075072096");
        assert!(payload.get("id").is_none());
    }
}
