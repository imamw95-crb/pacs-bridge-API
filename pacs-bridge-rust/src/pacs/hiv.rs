use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::pacs::audit;
use crate::pacs::encounter;
use crate::pacs::eresume::{self, ResumeService};
use crate::pacs::error::BridgeError;
use crate::pacs::patient_resolver;
use crate::pacs::paths;
use crate::pacs::satusehat::{self, SatusehatApi, SatusehatConfig};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HivRecord {
    pub id: u64,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub tanggal_reg: String,
    #[serde(default)]
    pub rm: String,
    #[serde(default)]
    pub nama: String,
    #[serde(default)]
    pub nik: String,
    #[serde(default)]
    pub jenis_kelamin: String,
    #[serde(default)]
    pub tanggal_lahir: String,
    #[serde(default)]
    pub umur: String,
    #[serde(default)]
    pub alamat: String,
    #[serde(default)]
    pub icd: String,
    #[serde(default)]
    pub diagnosa: String,
    #[serde(default)]
    pub noreg_siha: String,
    #[serde(default)]
    pub jenis_layanan: String,
    #[serde(default)]
    pub tanggal_input: String,
    #[serde(default)]
    pub id_reguniq: String,
    #[serde(default)]
    pub id_pasien: String,
    #[serde(default)]
    pub id_pasienhiv: String,
    #[serde(default)]
    pub satusehat_patient_id: String,
    #[serde(default)]
    pub satusehat_practitioner_id: String,
    #[serde(default)]
    pub satusehat_encounter_id: String,
    #[serde(default)]
    pub satusehat_condition_ids: Vec<String>,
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
struct HivStore {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    records: Vec<HivRecord>,
}

#[derive(Debug, Clone, Default)]
pub struct HivFilter {
    pub tgl_awal: String,
    pub tgl_akhir: String,
    pub status_sync: String,
    pub search: String,
}

pub struct HivService {
    path: PathBuf,
}

impl Default for HivService {
    fn default() -> Self {
        Self::new()
    }
}

impl HivService {
    pub fn new() -> Self {
        Self {
            path: paths::hiv_register_file(),
        }
    }

    fn load(&self) -> HivStore {
        let Ok(raw) = std::fs::read_to_string(&self.path) else {
            return HivStore::default();
        };
        serde_json::from_str::<HivStore>(&raw).unwrap_or_default()
    }

    fn save(&self, store: &HivStore) -> Result<(), BridgeError> {
        paths::ensure_parent(&self.path);
        let json = serde_json::to_string_pretty(store)
            .map_err(|error| BridgeError::internal(format!("Gagal encode data HIV: {error}")))?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, format!("{json}\n")).map_err(|_| {
            BridgeError::internal("Tidak bisa menulis data HIV (cek izin folder data/)")
        })?;
        if std::fs::rename(&tmp, &self.path).is_err() {
            let _ = std::fs::remove_file(&self.path);
            std::fs::rename(&tmp, &self.path)
                .map_err(|_| BridgeError::internal("Tidak bisa menyimpan data HIV"))?;
        }
        Ok(())
    }

    pub fn get(&self, id: u64) -> Option<HivRecord> {
        self.load().records.into_iter().find(|rec| rec.id == id)
    }

    pub fn list(&self, filter: &HivFilter) -> Vec<Value> {
        let store = self.load();
        let search = filter.search.trim().to_lowercase();
        let status = filter.status_sync.trim().to_lowercase();
        let mut records: Vec<&HivRecord> = store
            .records
            .iter()
            .filter(|rec| {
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
                        "{} {} {} {} {}",
                        rec.rm, rec.nama, rec.nik, rec.id_reguniq, rec.icd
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
            (b.tanggal_reg.as_str(), b.id).cmp(&(a.tanggal_reg.as_str(), a.id))
        });
        records.into_iter().map(record_value).collect()
    }

    pub async fn fetch_from_simrs(
        &self,
        from_ymd: &str,
        to_ymd: &str,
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
        let from = eresume::normalize_ymd(from_ymd);
        let to = eresume::normalize_ymd(to_ymd);
        if from.is_empty() || to.is_empty() {
            return Err(BridgeError::validation(
                "Tanggal awal dan akhir harus valid (YYYY-MM-DD).",
            ));
        }
        let rows = satusehat::simrs_hiv_registrations(&config, &ymd_dmy(&from), &ymd_dmy(&to)).await?;
        let now = audit::now_rfc3339();
        let mut store = self.load();
        let mut inserted = 0usize;
        let mut updated = 0usize;
        for row in rows {
            let tanggal = eresume::normalize_ymd(&row.tanggal_reg);
            let key = if !row.id_reguniq.trim().is_empty() {
                row.id_reguniq.trim().to_owned()
            } else {
                format!("{}|{}|{}", row.rm.trim(), tanggal, row.icd.trim())
            };
            if key.is_empty() {
                continue;
            }
            if let Some(existing) = store.records.iter_mut().find(|rec| rec.key == key) {
                let mut changed = false;
                let mut set = |field: &mut String, value: &str| {
                    if field != value {
                        *field = value.to_owned();
                        changed = true;
                    }
                };
                set(&mut existing.tanggal_reg, &tanggal);
                set(&mut existing.rm, row.rm.trim());
                set(&mut existing.nama, row.nama.trim());
                set(&mut existing.nik, row.nik.trim());
                set(&mut existing.jenis_kelamin, row.jenis_kelamin.trim());
                set(&mut existing.tanggal_lahir, row.tanggal_lahir.trim());
                set(&mut existing.umur, row.umur.trim());
                set(&mut existing.alamat, row.alamat.trim());
                set(&mut existing.icd, row.icd.trim());
                set(&mut existing.diagnosa, row.diagnosa.trim());
                set(&mut existing.noreg_siha, row.noreg_siha.trim());
                set(&mut existing.jenis_layanan, row.jenis_layanan.trim());
                set(&mut existing.tanggal_input, row.tanggal_input.trim());
                set(&mut existing.id_reguniq, row.id_reguniq.trim());
                set(&mut existing.id_pasien, row.id_pasien.trim());
                set(&mut existing.id_pasienhiv, row.id_pasienhiv.trim());
                if changed {
                    existing.updated_at = now.clone();
                    existing.updated_by = user.to_owned();
                    if existing.satusehat_sync_status == "synced" {
                        existing.satusehat_sync_status = "pending".to_owned();
                        existing.satusehat_sync_message = "Data HIV SIMRS berubah.".to_owned();
                    }
                    updated += 1;
                }
                continue;
            }
            store.next_id += 1;
            let id = store.next_id;
            store.records.push(HivRecord {
                id,
                key,
                tanggal_reg: tanggal,
                rm: row.rm.trim().to_owned(),
                nama: row.nama.trim().to_owned(),
                nik: row.nik.trim().to_owned(),
                jenis_kelamin: row.jenis_kelamin.trim().to_owned(),
                tanggal_lahir: row.tanggal_lahir.trim().to_owned(),
                umur: row.umur.trim().to_owned(),
                alamat: row.alamat.trim().to_owned(),
                icd: row.icd.trim().to_owned(),
                diagnosa: row.diagnosa.trim().to_owned(),
                noreg_siha: row.noreg_siha.trim().to_owned(),
                jenis_layanan: row.jenis_layanan.trim().to_owned(),
                tanggal_input: row.tanggal_input.trim().to_owned(),
                id_reguniq: row.id_reguniq.trim().to_owned(),
                id_pasien: row.id_pasien.trim().to_owned(),
                id_pasienhiv: row.id_pasienhiv.trim().to_owned(),
                satusehat_sync_status: "pending".to_owned(),
                created_at: now.clone(),
                updated_at: now.clone(),
                created_by: user.to_owned(),
                updated_by: user.to_owned(),
                ..Default::default()
            });
            inserted += 1;
        }
        self.save(&store)?;
        Ok(json!({
            "success": true,
            "fetched": inserted + updated,
            "inserted": inserted,
            "updated": updated,
            "total": store.records.len(),
        }))
    }

    pub async fn sync(&self, id: u64, user: &str) -> Result<Value, BridgeError> {
        let Some(mut record) = self.get(id) else {
            return Err(BridgeError::not_found("NOT_FOUND", "Data HIV tidak ditemukan."));
        };
        let config = SatusehatConfig::load();
        self.set_status(id, "syncing", "", user)?;
        match sync_hiv_record(&config, &mut record).await {
            Ok(hit) => {
                record.satusehat_patient_id = hit.patient_id.clone();
                record.satusehat_practitioner_id = hit.practitioner_id.clone();
                record.satusehat_encounter_id = hit.encounter_id.clone();
                record.satusehat_condition_ids = hit.condition_ids.clone();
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
                    "condition_ids": hit.condition_ids,
                    "user": user,
                });
                self.persist(&record, log)?;
                Ok(json!({
                    "success": true,
                    "status": "synced",
                    "message": record.satusehat_sync_message,
                    "encounter_id": record.satusehat_encounter_id,
                    "condition_ids": record.satusehat_condition_ids,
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
                .filter(|rec| rec.satusehat_sync_status != "synced")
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
                    if ok { synced += 1; } else { failed += 1; }
                    results.push(json!({
                        "id": id,
                        "rm": rec.rm,
                        "nama": rec.nama,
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

    pub async fn auto_sync(
        &self,
        days: u32,
        dry_run: bool,
        limit: usize,
    ) -> Result<Value, BridgeError> {
        let (from_dmy, to_dmy) = satusehat::date_window(days.max(1));
        let from_ymd = eresume::normalize_ymd(&from_dmy);
        let to_ymd = eresume::normalize_ymd(&to_dmy);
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
                rec.tanggal_reg.as_str() >= from_ymd.as_str()
                    && rec.tanggal_reg.as_str() <= to_ymd.as_str()
                    && rec.satusehat_sync_status != "synced"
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
            let Some(rec) = self.get(id) else { continue };
            if dry_run {
                results.push(json!({
                    "id": id,
                    "rm": rec.rm,
                    "nama": rec.nama,
                    "action": "dry-run-sync",
                }));
                continue;
            }
            match self.sync(id, "cron").await {
                Ok(value) => {
                    let ok = value.get("success").and_then(Value::as_bool).unwrap_or(false);
                    if ok { synced += 1; } else { failed += 1; }
                    results.push(json!({
                        "id": id,
                        "rm": rec.rm,
                        "nama": rec.nama,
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

    fn persist(&self, record: &HivRecord, log: Value) -> Result<(), BridgeError> {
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

struct HivSyncHit {
    patient_id: String,
    practitioner_id: String,
    encounter_id: String,
    condition_ids: Vec<String>,
    message: String,
}

async fn sync_hiv_record(
    config: &SatusehatConfig,
    record: &mut HivRecord,
) -> Result<HivSyncHit, (u16, String)> {
    if config.org_id.trim().is_empty() {
        return Err((0, "Organization ID SATUSEHAT belum dikonfigurasi.".to_owned()));
    }
    if config.client_id.trim().is_empty() || config.client_secret.trim().is_empty() {
        return Err((0, "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi.".to_owned()));
    }
    if record.rm.trim().is_empty() || record.tanggal_reg.trim().is_empty() {
        return Err((0, "No. RM / tanggal kunjungan HIV kosong.".to_owned()));
    }
    let diagnoses = parse_hiv_diagnoses(&record.icd, &record.diagnosa);
    if diagnoses.is_empty() {
        return Err((0, "Diagnosa ICD-10 HIV kosong/tidak valid.".to_owned()));
    }
    let token = SatusehatApi::from_config(config)
        .ok_or((0u16, "Client ID / Client Secret API SATUSEHAT belum dikonfigurasi.".to_owned()))?
        .token()
        .await
        .map_err(|error| (0u16, error.message))?;

    let dmy = ymd_dmy(&record.tanggal_reg);
    let regno_hint = if record.noreg_siha.trim().is_empty() {
        ""
    } else {
        record.noreg_siha.trim()
    };
    let source = satusehat::simrs_encounter_source(config, &record.rm, regno_hint, &dmy, &dmy)
        .await
        .map_err(|error| (error.status, error.message))?;
    let registration = source
        .registrations
        .iter()
        .find(|row| {
            eresume::normalize_ymd(&row.tanggal_reg) == record.tanggal_reg
                && (record.id_pasien.trim().is_empty()
                    || row.id_pasien.trim() == record.id_pasien.trim())
        })
        .or_else(|| {
            source.registrations.iter().find(|row| {
                !record.noreg_siha.trim().is_empty()
                    && row.regno.trim().eq_ignore_ascii_case(record.noreg_siha.trim())
            })
        })
        .or_else(|| source.registrations.first());
    let regno = if !record.noreg_siha.trim().is_empty() {
        record.noreg_siha.trim().to_owned()
    } else {
        registration
            .map(|row| row.regno.trim().to_owned())
            .unwrap_or_default()
    };
    let doctor = registration
        .map(|row| row.dokter.trim().to_owned())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            source
                .registrations
                .iter()
                .map(|row| row.dokter.trim())
                .find(|value| !value.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_default();

    let jenis = if record.jenis_layanan.eq_ignore_ascii_case("RANAP") {
        "RANAP"
    } else {
        "RAJAL"
    };
    let monitoring = satusehat::simrs_find_encounter(
        config,
        &record.rm,
        &regno,
        &record.tanggal_reg,
        jenis,
    )
    .await
    .map_err(|error| (error.status, error.message))?;

    let resume_encounter = if monitoring.is_none() && !regno.is_empty() {
        ResumeService::new().find_encounter_by_regno(&regno)
    } else {
        None
    };

    let mut patient_id = monitoring
        .as_ref()
        .map(|row| row.patient_ihs.trim().to_owned())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            resume_encounter
                .as_ref()
                .map(|resume| resume.satusehat_patient_id.trim().to_owned())
                .filter(|value| !value.is_empty())
        })
        .unwrap_or_default();
    let mut practitioner_id = resume_encounter
        .as_ref()
        .map(|resume| resume.satusehat_practitioner_id.trim().to_owned())
        .unwrap_or_default();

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
    let plan = encounter::plan_for_source(&record.jenis_layanan, "", &source.registrations);
    let params = encounter::EncounterParams {
        org_id: config.org_id.trim().to_owned(),
        regno: if regno.is_empty() {
            record.rm.trim().to_owned()
        } else {
            regno
        },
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
        diagnoses: diagnoses.clone(),
    };

    let (encounter_id, condition_ids, message) = if let Some(row) = monitoring {
        let encounter_id = row.id_encounter.trim().to_owned();
        let condition_ids =
            encounter::ensure_conditions_for_encounter(&token, &params, &encounter_id)
                .await
                .map_err(|error| (error.status, error.message))?;
        (
            encounter_id,
            condition_ids,
            "Encounter SIMRS dipakai ulang; Condition HIV berhasil dikirim ke SATUSEHAT.".to_owned(),
        )
    } else if let Some(resume) = resume_encounter {
        let encounter_id = resume.satusehat_encounter_id.trim().to_owned();
        let condition_ids =
            encounter::ensure_conditions_for_encounter(&token, &params, &encounter_id)
                .await
                .map_err(|error| (error.status, error.message))?;
        (
            encounter_id,
            condition_ids,
            "Encounter E-Resume dipakai ulang; Condition HIV berhasil dikirim ke SATUSEHAT.".to_owned(),
        )
    } else {
        if params.practitioner_id.trim().is_empty() {
            return Err((0, format!(
                "Dokter/DPJP tidak ditemukan di SIMRS/SATUSEHAT untuk Regno {} (No. RM {}).",
                params.regno, record.rm.trim()
            )));
        }
        let outcome = encounter::ensure_encounter(&token, &params, false)
            .await
            .map_err(|error| (error.status, error.message))?;
        (
            outcome.encounter_id,
            outcome.condition_ids,
            "Encounter + Condition HIV berhasil dibuat di SATUSEHAT.".to_owned(),
        )
    };

    Ok(HivSyncHit {
        patient_id,
        practitioner_id,
        encounter_id,
        condition_ids,
        message,
    })
}

fn parse_hiv_diagnoses(icd: &str, diagnosa: &str) -> Vec<(String, String)> {
    let codes: Vec<String> = icd
        .split([',', ';', '#'])
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| encounter::normalize_code(value))
        .filter(|code| !code.is_empty())
        .collect();
    let names: Vec<String> = diagnosa
        .split(',')
        .map(|value| value.trim().to_owned())
        .collect();
    let mut result: Vec<(String, String)> = Vec::new();
    for (index, code) in codes.into_iter().enumerate() {
        if result.iter().any(|(existing, _)| existing == &code) {
            continue;
        }
        let display = names
            .get(index)
            .filter(|value| !value.is_empty())
            .cloned()
            .unwrap_or_else(|| code.clone());
        result.push((code, display));
    }
    result
}

fn record_value(rec: &HivRecord) -> Value {
    json!({
        "id": rec.id,
        "key": rec.key,
        "tanggal_reg": rec.tanggal_reg,
        "rm": rec.rm,
        "nama": rec.nama,
        "nik": rec.nik,
        "jenis_kelamin": rec.jenis_kelamin,
        "tanggal_lahir": rec.tanggal_lahir,
        "umur": rec.umur,
        "alamat": rec.alamat,
        "icd": rec.icd,
        "diagnosa": rec.diagnosa,
        "noreg_siha": rec.noreg_siha,
        "jenis_layanan": rec.jenis_layanan,
        "tanggal_input": rec.tanggal_input,
        "id_reguniq": rec.id_reguniq,
        "id_pasien": rec.id_pasien,
        "id_pasienhiv": rec.id_pasienhiv,
        "satusehat_patient_id": rec.satusehat_patient_id,
        "satusehat_practitioner_id": rec.satusehat_practitioner_id,
        "satusehat_encounter_id": rec.satusehat_encounter_id,
        "satusehat_condition_ids": rec.satusehat_condition_ids,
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
    value.to_owned()
}
