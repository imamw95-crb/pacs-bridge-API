use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::pacs::audit;
use crate::pacs::encounter;
use crate::pacs::eresume::{self, ResumeService};
use crate::pacs::error::BridgeError;
use crate::pacs::orthanc::encode;
use crate::pacs::patient_resolver;
use crate::pacs::paths;
use crate::pacs::satusehat::{self, SatusehatApi, SatusehatConfig};

const SATUSEHAT_BASE: &str = "https://api-satusehat.kemkes.go.id";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GiziRecord {
    pub id: u64,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub aktif: bool,
    #[serde(default)]
    pub tanggal_reg: String,
    #[serde(default)]
    pub jam_reg: String,
    #[serde(default)]
    pub rm: String,
    #[serde(default)]
    pub regno: String,
    #[serde(default)]
    pub nama: String,
    #[serde(default)]
    pub umur: String,
    #[serde(default)]
    pub ranap: String,
    #[serde(default)]
    pub ruangan: String,
    #[serde(default)]
    pub diet: String,
    #[serde(default)]
    pub diet_name: String,
    #[serde(default)]
    pub diagnosa: String,
    #[serde(default)]
    pub dpjp: String,
    #[serde(default)]
    pub penjamin: String,
    #[serde(default)]
    pub id_reguniq: String,
    #[serde(default)]
    pub id_gizmaspasien: String,
    #[serde(default)]
    pub id_tradiet: String,
    #[serde(default)]
    pub ket: String,
    #[serde(default)]
    pub satusehat_patient_id: String,
    #[serde(default)]
    pub satusehat_practitioner_id: String,
    #[serde(default)]
    pub satusehat_encounter_id: String,
    #[serde(default)]
    pub satusehat_service_request_id: String,
    #[serde(default)]
    pub satusehat_nutrition_order_id: String,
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
struct GiziStore {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    records: Vec<GiziRecord>,
}

#[derive(Debug, Clone, Default)]
pub struct GiziFilter {
    pub tgl_awal: String,
    pub tgl_akhir: String,
    pub status_sync: String,
    pub search: String,
    pub aktif_only: bool,
}

pub struct GiziService {
    path: PathBuf,
}

impl Default for GiziService {
    fn default() -> Self {
        Self::new()
    }
}

impl GiziService {
    pub fn new() -> Self {
        Self {
            path: paths::gizi_orders_file(),
        }
    }

    fn load(&self) -> GiziStore {
        let Ok(raw) = std::fs::read_to_string(&self.path) else {
            return GiziStore::default();
        };
        serde_json::from_str::<GiziStore>(&raw).unwrap_or_default()
    }

    fn save(&self, store: &GiziStore) -> Result<(), BridgeError> {
        paths::ensure_parent(&self.path);
        let json = serde_json::to_string_pretty(store)
            .map_err(|error| BridgeError::internal(format!("Gagal encode data Gizi: {error}")))?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, format!("{json}\n")).map_err(|_| {
            BridgeError::internal("Tidak bisa menulis data Gizi (cek izin folder data/)")
        })?;
        if std::fs::rename(&tmp, &self.path).is_err() {
            let _ = std::fs::remove_file(&self.path);
            std::fs::rename(&tmp, &self.path)
                .map_err(|_| BridgeError::internal("Tidak bisa menyimpan data Gizi"))?;
        }
        Ok(())
    }

    pub fn get(&self, id: u64) -> Option<GiziRecord> {
        self.load().records.into_iter().find(|rec| rec.id == id)
    }

    pub fn list(&self, filter: &GiziFilter) -> Vec<Value> {
        let store = self.load();
        let search = filter.search.trim().to_lowercase();
        let status = filter.status_sync.trim().to_lowercase();
        let mut records: Vec<&GiziRecord> = store
            .records
            .iter()
            .filter(|rec| {
                if filter.aktif_only && !rec.aktif {
                    return false;
                }
                if !filter.tgl_awal.is_empty() && rec.tanggal_reg.as_str() < filter.tgl_awal.as_str() {
                    return false;
                }
                if !filter.tgl_akhir.is_empty() && rec.tanggal_reg.as_str() > filter.tgl_akhir.as_str() {
                    return false;
                }
                if !status.is_empty() && rec.satusehat_sync_status != status {
                    return false;
                }
                if !search.is_empty() {
                    let hay = format!(
                        "{} {} {} {} {} {}",
                        rec.rm, rec.nama, rec.regno, rec.id_reguniq, rec.diet_name, rec.diagnosa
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
            (b.aktif, b.tanggal_reg.as_str(), b.id).cmp(&(a.aktif, a.tanggal_reg.as_str(), a.id))
        });
        records.into_iter().map(record_value).collect()
    }

    pub async fn fetch_from_simrs(&self, user: &str) -> Result<Value, BridgeError> {
        let config = SatusehatConfig::load();
        if !config.configured() {
            return Err(BridgeError::new(
                400,
                "SIMRS_NOT_CONFIGURED",
                "URL, username, dan password SIMRS belum diisi di Pengaturan.",
            ));
        }
        let rows = satusehat::simrs_gizi_orders(&config).await?;
        let now = audit::now_rfc3339();
        let mut store = self.load();
        for rec in &mut store.records {
            rec.aktif = false;
        }
        let mut inserted = 0usize;
        let mut updated = 0usize;
        for row in rows {
            let tanggal = if row.tanggal_reg.trim().is_empty() {
                let (year, month, day, _, _, _) = audit::local_parts();
                format!("{year:04}-{month:02}-{day:02}")
            } else {
                eresume::normalize_ymd(&row.tanggal_reg)
            };
            let key = if !row.id_reguniq.trim().is_empty() {
                row.id_reguniq.trim().to_owned()
            } else {
                row.regno.trim().to_owned()
            };
            if key.is_empty() {
                continue;
            }
            let (diet, diet_name, diagnosa) = parse_diet(&row.diet_raw);
            if let Some(existing) = store.records.iter_mut().find(|rec| rec.key == key) {
                existing.aktif = true;
                let mut changed = false;
                let mut set = |field: &mut String, value: &str| {
                    if field != value {
                        *field = value.to_owned();
                        changed = true;
                    }
                };
                set(&mut existing.tanggal_reg, &tanggal);
                set(&mut existing.jam_reg, row.jam_reg.trim());
                set(&mut existing.rm, row.rm.trim());
                set(&mut existing.regno, row.regno.trim());
                set(&mut existing.nama, row.nama.trim());
                set(&mut existing.umur, row.umur.trim());
                set(&mut existing.ranap, row.ranap.trim());
                set(&mut existing.ruangan, row.ruangan.trim());
                set(&mut existing.diet, &diet);
                set(&mut existing.diet_name, &diet_name);
                set(&mut existing.diagnosa, &diagnosa);
                set(&mut existing.dpjp, row.dpjp.trim());
                set(&mut existing.penjamin, row.penjamin.trim());
                set(&mut existing.id_reguniq, row.id_reguniq.trim());
                set(&mut existing.id_gizmaspasien, row.id_gizmaspasien.trim());
                set(&mut existing.id_tradiet, row.id_tradiet.trim());
                set(&mut existing.ket, row.ket.trim());
                if diet_name.trim().is_empty() {
                    if existing.satusehat_sync_status != "skipped" {
                        existing.satusehat_sync_status = "skipped".to_owned();
                        existing.satusehat_sync_message =
                            "Diet belum diisi di SIMRS (tanda -).".to_owned();
                        existing.updated_at = now.clone();
                        existing.updated_by = user.to_owned();
                    }
                } else if changed {
                    existing.updated_at = now.clone();
                    existing.updated_by = user.to_owned();
                    if matches!(
                        existing.satusehat_sync_status.as_str(),
                        "synced" | "skipped"
                    ) || (existing.satusehat_sync_status == "error"
                        && crate::pacs::retry::is_permanent_error(&existing.satusehat_sync_message))
                    {
                        existing.satusehat_sync_status = "pending".to_owned();
                        existing.satusehat_sync_message = "Order/instruksi diet SIMRS berubah.".to_owned();
                    }
                    updated += 1;
                }
                continue;
            }
            store.next_id += 1;
            let id = store.next_id;
            let (status, status_message) = if diet_name.trim().is_empty() {
                ("skipped", "Diet belum diisi di SIMRS (tanda -).")
            } else {
                ("pending", "")
            };
            store.records.push(GiziRecord {
                id,
                key,
                aktif: true,
                tanggal_reg: tanggal,
                jam_reg: row.jam_reg.trim().to_owned(),
                rm: row.rm.trim().to_owned(),
                regno: row.regno.trim().to_owned(),
                nama: row.nama.trim().to_owned(),
                umur: row.umur.trim().to_owned(),
                ranap: row.ranap.trim().to_owned(),
                ruangan: row.ruangan.trim().to_owned(),
                diet,
                diet_name,
                diagnosa,
                dpjp: row.dpjp.trim().to_owned(),
                penjamin: row.penjamin.trim().to_owned(),
                id_reguniq: row.id_reguniq.trim().to_owned(),
                id_gizmaspasien: row.id_gizmaspasien.trim().to_owned(),
                id_tradiet: row.id_tradiet.trim().to_owned(),
                ket: row.ket.trim().to_owned(),
                satusehat_sync_status: status.to_owned(),
                satusehat_sync_message: status_message.to_owned(),
                created_at: now.clone(),
                updated_at: now.clone(),
                created_by: user.to_owned(),
                updated_by: user.to_owned(),
                ..Default::default()
            });
            inserted += 1;
        }
        let active = store.records.iter().filter(|rec| rec.aktif).count();
        self.save(&store)?;
        Ok(json!({
            "success": true,
            "fetched": inserted + updated,
            "inserted": inserted,
            "updated": updated,
            "total": store.records.len(),
            "active": active,
        }))
    }

    pub async fn sync(&self, id: u64, user: &str) -> Result<Value, BridgeError> {
        let Some(mut record) = self.get(id) else {
            return Err(BridgeError::not_found("NOT_FOUND", "Data Gizi tidak ditemukan."));
        };
        let config = SatusehatConfig::load();
        self.set_status(id, "syncing", "", user)?;
        match sync_gizi_record(&config, &mut record).await {
            Ok(hit) => {
                record.satusehat_patient_id = hit.patient_id.clone();
                record.satusehat_practitioner_id = hit.practitioner_id.clone();
                record.satusehat_encounter_id = hit.encounter_id.clone();
                record.satusehat_nutrition_order_id = hit.nutrition_order_id.clone();
                record.satusehat_sync_status = "synced".to_owned();
                record.satusehat_sync_message = hit.message.clone();
                record.satusehat_synced_at = audit::now_rfc3339();
                record.updated_at = audit::now_rfc3339();
                record.updated_by = user.to_owned();
                let log = json!({
                    "ts": audit::now_rfc3339(),
                    "action": "sync",
                    "http_status": 200,
                    "success": true,
                    "message": hit.message,
                    "encounter_id": hit.encounter_id,
                    "nutrition_order_id": hit.nutrition_order_id,
                    "user": user,
                });
                self.persist(&record, log)?;
                Ok(json!({
                    "success": true,
                    "status": "synced",
                    "message": record.satusehat_sync_message,
                    "encounter_id": record.satusehat_encounter_id,
                    "nutrition_order_id": record.satusehat_nutrition_order_id,
                    "record": record_value(&record),
                }))
            }
            Err((http_status, message)) => {
                record.satusehat_sync_status = "error".to_owned();
                record.satusehat_sync_message = message.clone();
                record.updated_at = audit::now_rfc3339();
                record.updated_by = user.to_owned();
                let log = json!({
                    "ts": audit::now_rfc3339(),
                    "action": "sync",
                    "http_status": http_status,
                    "success": false,
                    "message": message,
                    "user": user,
                });
                self.persist(&record, log)?;
                Ok(json!({
                    "success": false,
                    "status": "error",
                    "message": message,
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
        let mut targets: Vec<u64> = if !ids.is_empty() {
            ids.to_vec()
        } else {
            store
                .records
                .iter()
                .filter(|rec| {
                    rec.aktif
                        && !matches!(
                            rec.satusehat_sync_status.as_str(),
                            "synced" | "skipped"
                        )
                })
                .map(|rec| rec.id)
                .collect()
        };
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
                Ok(value) => {
                    let ok = value.get("success").and_then(Value::as_bool).unwrap_or(false);
                    if ok {
                        synced += 1;
                    } else {
                        failed += 1;
                    }
                    results.push(json!({
                        "id": id,
                        "rm": rec.rm,
                        "nama": rec.nama,
                        "diet": rec.diet_name,
                        "action": if ok { "synced" } else { "failed" },
                        "message": value.get("message").cloned().unwrap_or(Value::Null),
                    }));
                }
                Err(error) => {
                    failed += 1;
                    results.push(json!({
                        "id": id,
                        "rm": rec.rm,
                        "nama": rec.nama,
                        "diet": rec.diet_name,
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

    /// Kirim ulang order gizi (NutritionOrder) untuk record yang belum punya ID NutritionOrder,
    /// termasuk record lama yang sebelumnya terkirim sebagai ServiceRequest.
    pub async fn resync_nutrition_orders(
        &self,
        limit: usize,
        user: &str,
    ) -> Result<Value, BridgeError> {
        let store = self.load();
        let mut ids: Vec<u64> = store
            .records
            .iter()
            .filter(|rec| {
                !rec.diet_name.trim().is_empty()
                    && rec.satusehat_nutrition_order_id.trim().is_empty()
            })
            .map(|rec| rec.id)
            .collect();
        if limit > 0 && ids.len() > limit {
            ids.truncate(limit);
        }
        let mut synced = 0usize;
        let mut failed = 0usize;
        let mut results = Vec::new();
        for id in ids {
            let Some(rec) = self.get(id) else {
                continue;
            };
            match self.sync(id, user).await {
                Ok(value) => {
                    let ok = value.get("success").and_then(Value::as_bool).unwrap_or(false);
                    if ok {
                        synced += 1;
                    } else {
                        failed += 1;
                    }
                    results.push(json!({
                        "id": id,
                        "rm": rec.rm,
                        "nama": rec.nama,
                        "diet": rec.diet_name,
                        "action": if ok { "synced" } else { "failed" },
                        "nutrition_order_id": value.get("nutrition_order_id").cloned().unwrap_or(Value::Null),
                        "message": value.get("message").cloned().unwrap_or(Value::Null),
                    }));
                }
                Err(error) => {
                    failed += 1;
                    results.push(json!({
                        "id": id,
                        "rm": rec.rm,
                        "nama": rec.nama,
                        "diet": rec.diet_name,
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

    pub async fn auto_sync(&self, dry_run: bool, limit: usize) -> Result<Value, BridgeError> {
        let fetch = if dry_run {
            Value::Null
        } else {
            self.fetch_from_simrs("cron").await?
        };
        let store = self.load();
        let mut ranked: Vec<(u8, u64)> = store
            .records
            .iter()
            .filter(|rec| {
                rec.aktif
                    && !matches!(
                        rec.satusehat_sync_status.as_str(),
                        "synced" | "skipped"
                    )
                    && !(rec.satusehat_sync_status == "error"
                        && crate::pacs::retry::is_permanent_error(&rec.satusehat_sync_message))
            })
            .map(|rec| {
                (
                    if rec.satusehat_sync_status == "error" { 1 } else { 0 },
                    rec.id,
                )
            })
            .collect();
        ranked.sort_by_key(|(priority, id)| (*priority, *id));
        let mut targets: Vec<u64> = ranked.into_iter().map(|(_, id)| id).collect();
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
            if dry_run {
                results.push(json!({
                    "id": id,
                    "rm": rec.rm,
                    "nama": rec.nama,
                    "diet": rec.diet_name,
                    "action": "dry-run-sync",
                }));
                continue;
            }
            match self.sync(id, "cron").await {
                Ok(value) => {
                    let ok = value.get("success").and_then(Value::as_bool).unwrap_or(false);
                    if ok {
                        synced += 1;
                    } else {
                        failed += 1;
                    }
                    results.push(json!({
                        "id": id,
                        "rm": rec.rm,
                        "nama": rec.nama,
                        "diet": rec.diet_name,
                        "action": if ok { "synced" } else { "failed" },
                        "message": value.get("message").cloned().unwrap_or(Value::Null),
                    }));
                }
                Err(error) => {
                    failed += 1;
                    results.push(json!({
                        "id": id,
                        "rm": rec.rm,
                        "nama": rec.nama,
                        "diet": rec.diet_name,
                        "action": "failed",
                        "message": error.message,
                    }));
                }
            }
        }
        Ok(json!({
            "dry_run": dry_run,
            "fetch": fetch,
            "synced": synced,
            "failed": failed,
            "results": results,
        }))
    }

    fn set_status(&self, id: u64, status: &str, message: &str, user: &str) -> Result<(), BridgeError> {
        let mut store = self.load();
        if let Some(rec) = store.records.iter_mut().find(|rec| rec.id == id) {
            rec.satusehat_sync_status = status.to_owned();
            rec.satusehat_sync_message = message.to_owned();
            rec.updated_at = audit::now_rfc3339();
            rec.updated_by = user.to_owned();
        }
        self.save(&store)
    }

    fn persist(&self, record: &GiziRecord, log: Value) -> Result<(), BridgeError> {
        let mut store = self.load();
        if let Some(item) = store.records.iter_mut().find(|rec| rec.id == record.id) {
            let logs = std::mem::take(&mut item.logs);
            *item = record.clone();
            item.logs = logs;
            item.logs.insert(0, log);
            if item.logs.len() > 50 {
                item.logs.truncate(50);
            }
        }
        self.save(&store)
    }
}

struct GiziSyncHit {
    patient_id: String,
    practitioner_id: String,
    encounter_id: String,
    nutrition_order_id: String,
    message: String,
}

async fn sync_gizi_record(
    config: &SatusehatConfig,
    record: &mut GiziRecord,
) -> Result<GiziSyncHit, (u16, String)> {
    if config.org_id.trim().is_empty() {
        return Err((0, "Organization ID SATUSEHAT belum dikonfigurasi.".to_owned()));
    }
    if config.client_id.trim().is_empty() || config.client_secret.trim().is_empty() {
        return Err((0, "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi.".to_owned()));
    }
    if record.rm.trim().is_empty()
        || record.regno.trim().is_empty()
        || record.tanggal_reg.trim().is_empty()
    {
        return Err((0, "No. RM / No. Reg / tanggal registrasi Gizi kosong.".to_owned()));
    }
    if record.diet_name.trim().is_empty() {
        return Err((0, "Diet Gizi belum diisi di SIMRS (tanda -).".to_owned()));
    }
    let token = SatusehatApi::from_config(config)
        .ok_or((0u16, "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi.".to_owned()))?
        .token()
        .await
        .map_err(|error| (0u16, error.message))?;

    let mut patient_id = record.satusehat_patient_id.trim().to_owned();
    let mut practitioner_id = record.satusehat_practitioner_id.trim().to_owned();
    let mut encounter_id = record.satusehat_encounter_id.trim().to_owned();

    if encounter_id.is_empty() {
        let monitoring = satusehat::simrs_find_encounter(
            config,
            &record.rm,
            &record.regno,
            &record.tanggal_reg,
            "RANAP",
        )
        .await
        .map_err(|error| (error.status, error.message))?;
        let resume_encounter = if monitoring.is_none() {
            ResumeService::new().find_encounter_by_regno(&record.regno)
        } else {
            None
        };
        if let Some(row) = monitoring {
            encounter_id = row.id_encounter.trim().to_owned();
            if patient_id.is_empty() {
                patient_id = row.patient_ihs.trim().to_owned();
            }
        } else if let Some(resume) = resume_encounter {
            encounter_id = resume.satusehat_encounter_id.trim().to_owned();
            if patient_id.is_empty() {
                patient_id = resume.satusehat_patient_id.trim().to_owned();
            }
            if practitioner_id.is_empty() {
                practitioner_id = resume.satusehat_practitioner_id.trim().to_owned();
            }
        } else {
            let dmy = ymd_dmy(&record.tanggal_reg);
            let source =
                satusehat::simrs_encounter_source(config, &record.rm, &record.regno, &dmy, &dmy)
                    .await
                    .map_err(|error| (error.status, error.message))?;
            let doctor = if !record.dpjp.trim().is_empty() {
                record.dpjp.trim().to_owned()
            } else {
                source
                    .registrations
                    .iter()
                    .map(|row| row.dokter.trim())
                    .find(|value| !value.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_default()
            };
            if patient_id.is_empty() {
                let input = eresume::patient_resolve_input_from_source(&record.rm, &record.nama, &source);
                patient_id = patient_resolver::resolve_patient_ihs(&token, &input)
                    .await
                    .map_err(|error| (0u16, error.to_string()))?;
            }
            if practitioner_id.is_empty() && !doctor.is_empty() {
                if let Some((id, _)) =
                    eresume::find_practitioner(config, &token, config.org_id.trim(), &doctor)
                        .await
                        .map_err(|error| (0u16, error.message))?
                {
                    practitioner_id = id;
                }
            }
            if practitioner_id.is_empty() {
                return Err((
                    0,
                    format!(
                        "Dokter/DPJP tidak ditemukan di SATUSEHAT untuk Regno {} (No. RM {}).",
                        record.regno.trim(),
                        record.rm.trim()
                    ),
                ));
            }
            let plan = encounter::plan_for_source(&record.ranap, "", &source.registrations);
            let params = encounter::EncounterParams {
                org_id: config.org_id.trim().to_owned(),
                regno: record.regno.trim().to_owned(),
                patient_ihs: patient_id.clone(),
                patient_name: if record.nama.trim().is_empty() {
                    source.patient.nama.trim().to_owned()
                } else {
                    record.nama.trim().to_owned()
                },
                practitioner_id: practitioner_id.clone(),
                practitioner_name: doctor,
                class_code: plan.class_code,
                class_display: plan.class_display,
                location_id: plan.location_id,
                location_display: plan.location_display,
                start: record.tanggal_reg.clone(),
                end: record.tanggal_reg.clone(),
                diagnoses: Vec::new(),
            };
            let outcome = encounter::ensure_open_encounter(&token, &params, false)
                .await
                .map_err(|error| (error.status, error.message))?;
            encounter_id = outcome.encounter_id;
        }
    }
    if patient_id.is_empty() {
        return Err((0, "IHS ID Patient belum tersedia untuk instruksi gizi ini.".to_owned()));
    }
    if practitioner_id.is_empty() && !record.dpjp.trim().is_empty() {
        if let Some((id, _)) =
            eresume::find_practitioner(config, &token, config.org_id.trim(), record.dpjp.trim())
                .await
                .map_err(|error| (0u16, error.message))?
        {
            practitioner_id = id;
        }
    }

    let org_id = config.org_id.trim();
    let identifier_system = format!("http://sys-ids.kemkes.go.id/nutrition-order/{org_id}");
    let identifier_value = format!("gizi-{}", record.key.trim());
    let date_iso = ymd_jam_to_utc_iso(&record.tanggal_reg, &record.jam_reg);
    record.satusehat_patient_id = patient_id.clone();
    record.satusehat_practitioner_id = practitioner_id.clone();
    record.satusehat_encounter_id = encounter_id.clone();

    let (diet_code, diet_display) = diet_type_snomed(&record.diet_name);
    let mut oral_diet = json!({
        "type": [{
            "coding": [{
                "system": "http://snomed.info/sct",
                "code": diet_code,
                "display": diet_display,
            }],
            "text": record.diet_name.trim(),
        }],
    });
    let instruction = if !record.ket.trim().is_empty() {
        record.ket.trim()
    } else {
        record.diet.trim()
    };
    if !instruction.is_empty() {
        oral_diet["instruction"] = json!(instruction);
    }

    let mut payload = json!({
        "resourceType": "NutritionOrder",
        "identifier": [{
            "system": identifier_system,
            "use": "official",
            "value": identifier_value,
        }],
        "status": "active",
        "intent": "order",
        "patient": {
            "reference": format!("Patient/{patient_id}"),
            "display": record.nama.trim(),
        },
        "encounter": {"reference": format!("Encounter/{encounter_id}")},
        "dateTime": date_iso,
        "oralDiet": oral_diet,
    });
    if !practitioner_id.trim().is_empty() {
        if let Some(object) = payload.as_object_mut() {
            object.insert(
                "orderer".to_owned(),
                json!({
                    "reference": format!("Practitioner/{practitioner_id}"),
                    "display": record.dpjp.trim(),
                }),
            );
        }
    }
    let mut note_parts: Vec<String> = Vec::new();
    if !record.diagnosa.trim().is_empty() {
        note_parts.push(format!("Diagnosa: {}", record.diagnosa.trim()));
    }
    if !record.ranap.trim().is_empty() || !record.ruangan.trim().is_empty() {
        note_parts.push(format!(
            "Ruangan: {} {}",
            record.ranap.trim(),
            record.ruangan.trim()
        ));
    }
    if !record.ket.trim().is_empty() {
        note_parts.push(format!("Keterangan: {}", record.ket.trim()));
    }
    if !note_parts.is_empty() {
        if let Some(object) = payload.as_object_mut() {
            object.insert(
                "note".to_owned(),
                json!([{ "text": note_parts.join("; ") }]),
            );
        }
    }

    let mut existing_id = record.satusehat_nutrition_order_id.trim().to_owned();
    if existing_id.is_empty() {
        let search_url = format!(
            "{SATUSEHAT_BASE}/fhir-r4/v1/NutritionOrder?identifier={}",
            encode(&format!("{identifier_system}|{identifier_value}"))
        );
        if let Ok(response) = ss_send("GET", &search_url, &token, None).await {
            if (200..300).contains(&response.status) {
                if let Ok(value) = serde_json::from_str::<Value>(&response.body) {
                    existing_id = value
                        .get("entry")
                        .and_then(Value::as_array)
                        .and_then(|entries| entries.first())
                        .and_then(|entry| entry.get("resource"))
                        .and_then(|resource| resource.get("id"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_owned)
                        .unwrap_or_default();
                }
            }
        }
    }
    if !existing_id.trim().is_empty() {
        if let Some(object) = payload.as_object_mut() {
            object.insert(
                "id".to_owned(),
                Value::String(existing_id.trim().to_owned()),
            );
        }
    }
    let body = serde_json::to_string(&payload)
        .map_err(|error| (0u16, format!("Gagal encode payload NutritionOrder Gizi: {error}")))?;
    let (method, url) = if existing_id.is_empty() {
        ("POST", format!("{SATUSEHAT_BASE}/fhir-r4/v1/NutritionOrder"))
    } else {
        (
            "PUT",
            format!(
                "{SATUSEHAT_BASE}/fhir-r4/v1/NutritionOrder/{}",
                encode(existing_id.trim())
            ),
        )
    };
    let response = ss_send(method, &url, &token, Some(&body)).await?;
    if !(200..300).contains(&response.status) {
        return Err((
            response.status,
            extract_satusehat_error(&response.body, response.status),
        ));
    }
    let decoded: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
    let nutrition_order_id = decoded
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or(existing_id);
    if nutrition_order_id.trim().is_empty() {
        return Err((response.status, "Respons SATUSEHAT tidak memuat ID NutritionOrder.".to_owned()));
    }
    Ok(GiziSyncHit {
        patient_id,
        practitioner_id,
        encounter_id,
        nutrition_order_id: nutrition_order_id.clone(),
        message: if method == "POST" {
            "NutritionOrder instruksi gizi berhasil dibuat di SATUSEHAT.".to_owned()
        } else {
            "NutritionOrder instruksi gizi berhasil diperbarui di SATUSEHAT.".to_owned()
        },
    })
}

async fn ss_send(
    method: &str,
    url: &str,
    token: &str,
    body: Option<&str>,
) -> Result<crate::pacs::ss_http::HttpResponse, (u16, String)> {
    let headers = vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("Accept".to_owned(), "application/json".to_owned()),
        ("Content-Type".to_owned(), "application/json".to_owned()),
    ];
    crate::pacs::ss_http::request(method, url, &headers, body, 30)
        .await
        .map_err(|error| (0u16, format!("Koneksi ke API SATUSEHAT gagal: {error}")))
}

fn extract_satusehat_error(body: &str, status: u16) -> String {
    let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let mut messages: Vec<String> = Vec::new();
    if let Some(issues) = value
        .get("issue")
        .and_then(Value::as_array)
        .or_else(|| {
            value
                .get("OperationOutcome")
                .and_then(|outcome| outcome.get("issue"))
                .and_then(Value::as_array)
        })
    {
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
                .or_else(|| issue.get("text").and_then(Value::as_str))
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
            "NutritionOrder Gizi ditolak.".to_owned()
        } else {
            messages.join(" | ")
        }
    )
}

fn parse_diet(raw: &str) -> (String, String, String) {
    let cleaned = clean_html(raw);
    let (name_part, diagnosa_part) = match cleaned.split_once(':') {
        Some((left, right)) => (left.trim(), right.trim()),
        None => (cleaned.trim(), ""),
    };
    let diet_name = name_part
        .trim_start_matches(|ch: char| {
            ch == '•' || ch == '-' || ch == '*' || ch.is_whitespace()
        })
        .trim()
        .to_owned();
    let diagnosa = diagnosa_part
        .trim()
        .trim_end_matches([';', ' ', '.'])
        .trim()
        .to_owned();
    let diet = cleaned.trim().to_owned();
    (diet, diet_name, diagnosa)
}

/// Pemetaan nama diet SIMRS ke kode SNOMED CT (diet-type) untuk `NutritionOrder.oralDiet.type`.
fn diet_type_snomed(diet_name: &str) -> (&'static str, &'static str) {
    let upper = diet_name.to_uppercase();
    let has = |needle: &str| upper.contains(needle);
    if has("DM") || has("DIABETES") || has("DIABETIK") {
        ("160670007", "Diabetic diet")
    } else if has("TKTP") || has("TINGGI KALORI") || has("TINGGI PROTEIN") {
        ("68097001", "Increased calorie diet")
    } else if has("RG") || has("RENDAH GARAM") || has("LOW SODIUM") {
        ("386619000", "Low sodium diet")
    } else if has("PURIN") {
        ("22745007", "Purine restricted diet")
    } else if has("RENDAH PROTEIN") || has("R.PROTEIN") {
        ("160673009", "Low protein diet")
    } else if has("CAIR") || has("LIQUID") || has("SONDE") {
        ("10888001", "Liquid diet")
    } else if has("GINJAL") || has("RENAL") || has("CKD") {
        ("33489005", "Renal disease diet")
    } else if has("RENDAH LEMAK") || has("LOW FAT") {
        ("16208003", "Low fat diet")
    } else if has("LUNAK") || has("BUBUR") || has("SOFT") {
        ("78150000", "Soft diet")
    } else {
        ("41449007", "General diet")
    }
}

fn clean_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    let decoded = out
        .replace("&bull;", "•")
        .replace("&#8226;", "•")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn record_value(rec: &GiziRecord) -> Value {
    json!({
        "id": rec.id,
        "key": rec.key,
        "aktif": rec.aktif,
        "tanggal_reg": rec.tanggal_reg,
        "jam_reg": rec.jam_reg,
        "rm": rec.rm,
        "regno": rec.regno,
        "nama": rec.nama,
        "umur": rec.umur,
        "ranap": rec.ranap,
        "ruangan": rec.ruangan,
        "diet": rec.diet,
        "diet_name": rec.diet_name,
        "diagnosa": rec.diagnosa,
        "dpjp": rec.dpjp,
        "penjamin": rec.penjamin,
        "id_reguniq": rec.id_reguniq,
        "id_gizmaspasien": rec.id_gizmaspasien,
        "id_tradiet": rec.id_tradiet,
        "ket": rec.ket,
        "satusehat_patient_id": rec.satusehat_patient_id,
        "satusehat_practitioner_id": rec.satusehat_practitioner_id,
        "satusehat_encounter_id": rec.satusehat_encounter_id,
        "satusehat_service_request_id": rec.satusehat_service_request_id,
        "satusehat_nutrition_order_id": rec.satusehat_nutrition_order_id,
        "satusehat_sync_status": rec.satusehat_sync_status,
        "satusehat_sync_message": rec.satusehat_sync_message,
        "satusehat_synced_at": rec.satusehat_synced_at,
        "created_at": rec.created_at,
        "updated_at": rec.updated_at,
        "created_by": rec.created_by,
        "updated_by": rec.updated_by,
        "logs": rec.logs,
    })
}

fn ymd_dmy(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 10 && value.as_bytes().get(4) == Some(&b'-') {
        return format!("{}/{}/{}", &value[8..10], &value[5..7], &value[0..4]);
    }
    if value.len() == 8 && value.chars().all(|ch| ch.is_ascii_digit()) {
        return format!("{}/{}/{}", &value[6..8], &value[4..6], &value[0..4]);
    }
    value.to_owned()
}

fn ymd_iso(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 10 && value.as_bytes().get(4) == Some(&b'-') {
        return value[0..10].to_owned();
    }
    if value.len() == 8 && value.chars().all(|ch| ch.is_ascii_digit()) {
        return format!("{}-{}-{}", &value[0..4], &value[4..6], &value[6..8]);
    }
    value.to_owned()
}

/// Konversi tanggal (ymd/iso) + jam WIB menjadi UTC ISO `YYYY-MM-DDThh:mm:ss+00:00`.
fn ymd_jam_to_utc_iso(ymd: &str, jam: &str) -> String {
    let iso = ymd_iso(ymd);
    let parts: Vec<&str> = iso.split('-').collect();
    if parts.len() != 3 {
        return format!("{iso}T00:00:00+00:00");
    }
    let Ok(mut year) = parts[0].parse::<i32>() else {
        return format!("{iso}T00:00:00+00:00");
    };
    let Ok(mut month) = parts[1].parse::<u32>() else {
        return format!("{iso}T00:00:00+00:00");
    };
    let Ok(mut day) = parts[2].parse::<u32>() else {
        return format!("{iso}T00:00:00+00:00");
    };
    let time_parts: Vec<&str> = jam.trim().split(':').collect();
    let hour = time_parts
        .first()
        .and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(0);
    let minute = time_parts
        .get(1)
        .and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(0);
    let second = time_parts
        .get(2)
        .and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(0);
    let mut hour = hour % 24;
    let minute = minute % 60;
    let second = second % 60;
    if hour < 7 {
        hour += 24;
        if day > 1 {
            day -= 1;
        } else {
            day = days_in_month(year, month);
            if month > 1 {
                month -= 1;
            } else {
                month = 12;
                year -= 1;
            }
        }
    }
    hour -= 7;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}+00:00")
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

#[cfg(test)]
mod tests {
    use super::{diet_type_snomed, parse_diet, ymd_jam_to_utc_iso};

    #[test]
    fn diet_dash_dianggap_kosong() {
        let (_, name, diagnosa) = parse_diet("<b> &bull; -:  ; ");
        assert!(name.is_empty());
        assert!(diagnosa.is_empty());
    }

    #[test]
    fn diet_dan_diagnosa_dipisah() {
        let (_, name, diagnosa) = parse_diet(
            "<b> &bull; NASI-TKTP</b>:Ca thyroid post isthmolobectomy dekstra ; ",
        );
        assert_eq!(name, "NASI-TKTP");
        assert_eq!(diagnosa, "Ca thyroid post isthmolobectomy dekstra");
    }

    #[test]
    fn diet_snomed_mapping() {
        assert_eq!(diet_type_snomed("BUBUR-DM (DIET DIABETES MELITUS)").0, "160670007");
        assert_eq!(diet_type_snomed("NASI-TKTP").0, "68097001");
        assert_eq!(diet_type_snomed("BUBUR-RG (RENDAH GARAM)").0, "386619000");
        assert_eq!(diet_type_snomed("NASI-BIASA").0, "41449007");
    }

    #[test]
    fn tanggal_jam_wib_menjadi_utc() {
        assert_eq!(
            ymd_jam_to_utc_iso("2026-12-16", "12:44:50"),
            "2026-12-16T05:44:50+00:00"
        );
        assert_eq!(
            ymd_jam_to_utc_iso("20261216", "03:10:00"),
            "2026-12-15T20:10:00+00:00"
        );
        assert_eq!(
            ymd_jam_to_utc_iso("2026-12-16", ""),
            "2026-12-15T17:00:00+00:00"
        );
    }
}
